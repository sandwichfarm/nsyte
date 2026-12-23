//! The deployment root is selected locally. A downloaded manifest path is untrusted.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, ensure};

use crate::FileEntry;

pub(super) fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Normalize before walking, preserving a symlinked root's name for ignore patterns.
pub(super) fn resolve(cwd: &Path, dir: &Path) -> PathBuf {
    let mut path = PathBuf::new();
    for component in cwd.join(dir).components() {
        if component == Component::ParentDir {
            path.pop();
        } else {
            path.push(component);
        }
    }
    path
}

pub(super) fn relative(cwd: &Path, target: &Path) -> PathBuf {
    let mut up = PathBuf::new();
    for base in cwd.ancestors() {
        if let Ok(tail) = target.strip_prefix(base) {
            return up.join(tail);
        }
        up.push("..");
    }
    // A Windows path on a different drive cannot be expressed relative to cwd.
    target.to_owned()
}

/// Resolve a scanned file for preflight, allowing links to files inside the site.
pub fn local_path(dir: &Path, file: &FileEntry) -> Result<PathBuf> {
    resolve_file(&dir.canonicalize()?, &file.path)
}

pub(super) fn resolve_file(root: &Path, path: &str) -> Result<PathBuf> {
    let relative = path.strip_prefix('/').unwrap_or(path);
    let file = root.join(relative).canonicalize()?;
    ensure!(file.starts_with(root), "File outside deployment directory");
    ensure!(file.is_file(), "Not a regular file");
    Ok(file)
}

/// Join an untrusted site path under a local destination, without URL decoding it.
///
/// Reject links at every existing step, including dangling links and the final filename.
/// Call this immediately before accessing the file. The result is a path, not an open handle.
pub fn safe_path(root: &Path, remote: &str) -> Result<PathBuf> {
    let relative = remote.strip_prefix('/').unwrap_or(remote);
    let mut path = root.to_path_buf();
    check_link(&path, true)?;
    let mut segments = relative.split('/').peekable();
    while let Some(segment) = segments.next() {
        ensure!(
            !matches!(segment, "" | "." | "..")
                && !segment.contains(['\\', ':', '\0'])
                && !segment.chars().any(char::is_control),
            "Unsafe file path"
        );
        #[cfg(windows)]
        ensure!(windows_filename(segment), "Unsafe Windows file path");
        path.push(segment);
        check_link(&path, segments.peek().is_some())?;
    }
    Ok(path)
}

fn check_link(path: &Path, parent: bool) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                !metadata.is_symlink(),
                "Unsafe file path through symbolic link"
            );
            ensure!(
                !parent || metadata.is_dir(),
                "Output parent is not a directory"
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                ensure!(
                    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "Unsafe file path through a reparse point"
                );
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(super) fn windows_filename(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !segment.ends_with([' ', '.'])
        && !segment.contains(['<', '>', '"', '|', '?', '*'])
        && !matches!(
            stem.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}
