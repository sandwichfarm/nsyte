//! Local deployment files, ignore rules and path handling shared with downloads.

mod ignore;
mod paths;

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use icu_collator::{Collator, CollatorBorrowed};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::{FileEntry, ui::Logger};

pub use ignore::{DEFAULT_IGNORE_PATTERNS, IgnoreRules};
pub use paths::{local_path, safe_path};

/// Included paths are relative to the upload root. Ignored paths are relative to the CWD.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub files: Vec<FileEntry>,
    pub ignored: Vec<String>,
}

/// Use the same Unicode ordering as the CLI's English localeCompare calls.
pub fn path_order(left: &str, right: &str) -> Ordering {
    static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
        Collator::try_new(Default::default(), Default::default()).expect("compiled collation data")
    });
    COLLATOR.compare(left, right)
}

/// Lowercase SHA-256 digest for Blossom blobs and manifest path tags.
pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Use the exact MIME types (including charset parameters) served by the Deno CLI.
pub fn content_type(path: &str) -> String {
    // Snapshot of @std/media-types 1.1.0: contentType("." + ext) for each unique
    // extension in vendor/db.ts, sorted by extension. No runtime registry lookup.
    static TYPES: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
        include_str!("files/content-types.tsv")
            .lines()
            .filter_map(|row| row.split_once('\t'))
            .collect()
    });
    let extension = Path::new(path)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    TYPES
        .get(extension.as_str())
        .copied()
        .unwrap_or("application/octet-stream")
        .to_owned()
}

/// Read a deployment from disk, including ignored entries for the verbose report.
pub fn scan(dir: &Path) -> Result<Scan> {
    std::env::current_dir()
        .context("Failed to determine the working directory")
        .and_then(|cwd| scan_from(&cwd, dir))
        .map_err(|error| {
            Logger::new("files").error(format!(
                "Failed to scan directory {}: {error:#}",
                dir.display()
            ));
            anyhow::anyhow!("Failed to scan directory: {error:#}")
        })
}

fn scan_from(cwd: &Path, dir: &Path) -> Result<Scan> {
    let log = Logger::new("files");
    log.info(format!("Scanning local files in {}", dir.display()));
    let rules = IgnoreRules::read(cwd);
    let target = paths::resolve(cwd, dir);
    let prefix = paths::relative(cwd, &target);
    let mut result = Scan::default();

    // expandGlob("**/*") yields nothing for a missing root or a single file.
    let root = match target.canonicalize() {
        Ok(path) => Some(path),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            None
        }
        Err(error) => return Err(error.into()),
    };
    if let Some(root) = root.filter(|path| path.is_dir()) {
        // Never prune a matched directory. A later rule can re-include a child.
        for entry in WalkDir::new(&target).min_depth(1) {
            let entry = entry?;
            let relative = entry
                .path()
                .strip_prefix(&target)
                .expect("WalkDir entries use the supplied root");
            let site_path = paths::slashes(relative);
            let mut check = paths::slashes(&prefix.join(relative));
            let directory = entry.file_type().is_dir();
            if directory {
                check.push('/');
            }
            if rules.matches(&check, directory, &site_path) {
                let kind = if directory {
                    "directory (and contents)"
                } else {
                    "file"
                };
                log.debug(format!("Ignoring {kind}: {check}"));
                result.ignored.push(check);
            } else if entry.file_type().is_file() || entry.file_type().is_symlink() {
                match inspect(&root, &site_path) {
                    Ok(file) => result.files.push(file),
                    Err(error) => log.warn(format!(
                        "Could not get file stats for included file {}: {error:#}",
                        entry.path().display()
                    )),
                }
            }
        }
    }

    result.files.sort_by(|a, b| path_order(&a.path, &b.path));
    result.ignored.sort_by(|a, b| path_order(a, b));
    let suffix = if rules.has_file() {
        " (Used .nsyte-ignore from CWD)"
    } else {
        ""
    };
    log.info(format!(
        "Scan complete: {} files included, {} ignored.{suffix}",
        result.files.len(),
        result.ignored.len()
    ));
    Ok(result)
}

fn inspect(root: &Path, site_path: &str) -> Result<FileEntry> {
    let path = paths::resolve_file(root, site_path)?;
    File::open(&path)
        .map_err(anyhow::Error::from)
        .and_then(|mut file| inspect_stream(&mut file, site_path))
        .map_err(|error| {
            Logger::new("files").error(format!(
                "Failed to calculate hash for {}: {error}",
                path.display()
            ));
            anyhow::anyhow!("Failed to calculate file hash: {error}")
        })
}

/// Hash large files without buffering them in memory. Count the bytes actually read.
fn inspect_stream(source: &mut dyn io::Read, site_path: &str) -> Result<FileEntry> {
    let mut digest = Sha256::new();
    let size = io::copy(source, &mut digest)?;
    Ok(FileEntry {
        path: format!("/{site_path}"),
        size,
        content_type: content_type(site_path),
        sha256: hex::encode(digest.finalize()),
    })
}

/// Load bytes for deployment and refuse to upload changes made since the scan.
pub fn load(dir: &Path, file: &FileEntry) -> Result<Vec<u8>> {
    let data = local_path(dir, file)
        .and_then(|path| fs::read(path).map_err(Into::into))
        .map_err(|error| {
            let path = dir.join(file.path.trim_start_matches('/'));
            Logger::new("files").error(format!("Failed to load file {}: {error}", path.display()));
            anyhow::anyhow!("Failed to load file: {error}")
        })?;
    ensure!(
        hash(&data) == file.sha256,
        "Failed to load file: {} changed since scanning. Run deploy again.",
        file.path
    );
    Ok(data)
}

/// Deployment changes, retaining the original order of each input list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub to_transfer: Vec<FileEntry>,
    pub existing: Vec<FileEntry>,
    pub to_delete: Vec<FileEntry>,
}

fn normalized(path: &str) -> String {
    if path.starts_with('/') {
        format!("/{}", path.trim_start_matches('/').to_lowercase())
    } else {
        path.to_lowercase()
    }
}

/// Match by case-insensitive path, consuming each remote entry at most once.
pub fn compare(local: &[FileEntry], remote: &[FileEntry]) -> Comparison {
    let log = Logger::new("files");
    log.debug(format!(
        "Comparing {} local files with {} remote files",
        local.len(),
        remote.len()
    ));
    let mut by_path: HashMap<String, VecDeque<usize>> = HashMap::new();
    for (index, file) in remote.iter().enumerate() {
        by_path
            .entry(normalized(&file.path))
            .or_default()
            .push_back(index);
    }
    let mut matched = vec![false; remote.len()];
    let mut changes = Comparison::default();
    for file in local {
        let index = by_path
            .get_mut(&normalized(&file.path))
            .and_then(VecDeque::pop_front);
        let path = &file.path;
        if let Some(index) = index {
            matched[index] = true;
            if remote[index].sha256.is_empty() {
                log.debug(format!("File {path} has no remote hash, will upload"));
            } else if file.sha256 == remote[index].sha256 {
                log.debug(format!(
                    "File {path} already exists remotely with matching hash"
                ));
                changes.existing.push(file.clone());
                continue;
            } else {
                log.debug(format!(
                    "File {path} exists remotely but has different hash, will update"
                ));
            }
        } else {
            log.debug(format!("File {path} doesn't exist remotely, will upload"));
        }
        changes.to_transfer.push(file.clone());
    }
    changes.to_delete = remote
        .iter()
        .zip(matched)
        .filter(|(_, used)| !used)
        .map(|(file, _)| file.clone())
        .collect();
    log.debug(format!(
        "Comparison result: {} to upload, {} unchanged, {} to delete",
        changes.to_transfer.len(),
        changes.existing.len(),
        changes.to_delete.len()
    ));
    changes
}

#[cfg(test)]
mod tests;
