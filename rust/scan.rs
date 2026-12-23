//! Native secrets scan and the shared pre-deploy review.

mod detect;
mod report;

use std::{
    fs::File,
    io::{self, BufReader, IsTerminal, Read, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result};
use crossterm::terminal;
use report::{Report, View};
use walkdir::WalkDir;

use crate::{Args, Exit, FileEntry, files, ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Low,
    Medium,
    High,
}

/// JavaScript slices and pads previews by UTF-16 code unit. Decode a split
/// surrogate as U+FFFD, just as the reference terminal encoder does.
fn utf16_slice(value: &str, start: usize, len: usize) -> String {
    char::decode_utf16(value.encode_utf16().skip(start).take(len))
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

impl Level {
    fn parse(value: Option<&str>, warn: bool) -> Self {
        let input = value.unwrap_or("medium");
        match input.to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "high" => Self::High,
            "medium" => Self::Medium,
            _ => {
                if warn {
                    let input = detect::display_path(input);
                    println!(
                        "{}",
                        ui::yellow(format!(
                            r#"Unknown scan level "{input}", defaulting to "medium"."#
                        ))
                    );
                }
                Self::Medium
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Normalize the display path lexically, without resolving symlinks or
/// turning a relative directory argument into an absolute path.
fn normalized(folder: &str) -> PathBuf {
    let mut path = PathBuf::new();
    for component in Path::new(folder).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if path.file_name().is_some() => {
                path.pop();
            }
            Component::ParentDir if path.has_root() => {}
            _ => path.push(component),
        }
    }
    if path.as_os_str().is_empty() {
        path.push(".");
    }
    if folder.ends_with(std::path::is_separator) {
        path.push("");
    }
    path
}

fn read_file(
    dir: &Path,
    file: &FileEntry,
    level: Level,
) -> io::Result<Option<Vec<detect::Finding>>> {
    if detect::binary_extension(&file.path) {
        return Ok(None);
    }
    let path = files::local_path(dir, file).map_err(io::Error::other)?;
    detect::scan_reader(&file.path, BufReader::new(File::open(path)?), level)
}

fn scan_files(dir: &Path, entries: Vec<FileEntry>, level: Level) -> Report {
    Report::from_files(
        level,
        &mut entries.into_iter().map(|file| {
            let result = read_file(dir, &file, level);
            (file.path, result)
        }),
    )
}

fn scan_directory(dir: &Path, level: Level) -> Result<Report> {
    // Standalone scans include hidden files and do not apply .nsyte-ignore.
    // The deploy caller instead supplies its exact, filtered upload list.
    let mut entries = Vec::new();
    if dir.try_exists()? && dir.is_dir() {
        for entry in WalkDir::new(dir).min_depth(1) {
            let entry = entry?;
            if !entry.file_type().is_dir() {
                let path = entry
                    .path()
                    .strip_prefix(dir)?
                    .to_string_lossy()
                    .into_owned();
                entries.push(FileEntry {
                    path,
                    ..Default::default()
                });
            }
        }
        // expandGlob orders full relative paths by UTF-16 code unit.
        entries.sort_by(|a, b| a.path.encode_utf16().cmp(b.path.encode_utf16()));
    }
    Ok(scan_files(dir, entries, level))
}

/// Both expansion and approval require an interactive session. A redirected
/// stdin must never turn a piped response into consent to publish a finding.
fn can_read_key(args: &Args) -> bool {
    !args.flag("non-interactive")
        && !ui::non_interactive()
        && std::env::var_os("CI").unwrap_or_default().is_empty()
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
}

fn read_key() -> io::Result<u8> {
    let mut key = [0; 8];
    let bytes = io::stdin().read(&mut key)?;
    Ok(key[..bytes].first().copied().unwrap_or_default())
}

fn prompt_expand(out: &mut dyn Write, hidden: usize, read: fn() -> io::Result<u8>) -> Result<bool> {
    write!(
        out,
        "  {}  {} {}",
        ui::dim(format!("… {hidden} more")),
        ui::inverse(" e "),
        ui::dim("show all   any other key: continue")
    )?;
    out.flush()?;
    let key = read();
    write!(out, "\r\x1b[2K")?;
    out.flush()?;
    match key? {
        3 => Err(Exit(130).into()),
        b'e' | b'E' => Ok(true),
        _ => Ok(false),
    }
}

fn display(args: &Args, report: &Report, deploy: bool) -> Result<()> {
    let width = io::stdout()
        .is_terminal()
        .then(terminal::size)
        .and_then(Result::ok)
        .map(|(cols, _)| usize::from(cols))
        .filter(|&w| w > 0)
        .unwrap_or(80);
    let view = View {
        width,
        quiet: !deploy && args.flag("quiet"),
        verbose: args.flag("verbose"),
        deploy,
    };
    let expand: fn(&mut dyn Write, usize) -> Result<bool> = if can_read_key(args) {
        |out, hidden| {
            // Acquire raw mode before the key hint becomes visible so
            // an immediate Ctrl-C is read as a key instead of a signal.
            let _raw = ui::RawMode::enter()?;
            prompt_expand(out, hidden, read_key)
        }
    } else {
        |_, _| Ok(false)
    };
    report.write(&mut io::stdout().lock(), view, expand)
}

/// Scan a directory and exit with status 1 if any item needs review.
pub async fn run(args: &Args) -> Result<()> {
    let target = normalized(args.pos(0).unwrap_or("."));
    let level = Level::parse(args.get("scan-level"), true);
    println!(
        "{}",
        ui::cyan(format!(
            "Scanning {} for secrets ({} level)...",
            detect::display_path(&target.to_string_lossy()),
            level.name()
        ))
    );
    let report = tokio::task::spawn_blocking(move || scan_directory(&target, level))
        .await?
        .context("Error scanning for secrets")?;
    display(args, &report, false)?;
    if report.count() > 0 {
        return Err(Exit(1).into());
    }
    Ok(())
}

fn review(
    report: &Report,
    interactive: bool,
    confirm: &mut dyn FnMut(&str) -> Result<bool>,
) -> Result<()> {
    let likely = report.likely();
    if !interactive {
        let details = if likely > 0 {
            format!(" ({likely} likely secret(s))")
        } else {
            String::new()
        };
        eprintln!(
            "{}",
            ui::red(format!(
                "Deploy stopped: the secrets scan flagged {} item(s) to review{details}.",
                report.count()
            ))
        );
        eprintln!(
            "{}",
            ui::yellow(
                "Remove or .nsyte-ignore the files, or pass --skip-secrets-scan if they are safe to publish."
            )
        );
        return Err(Exit(1).into());
    }
    let prompt = if likely > 0 {
        format!("{likely} likely secret(s) found. Deploy anyway?")
    } else {
        "Deploy with the items above?".into()
    };
    if !confirm(&prompt)? {
        println!("Deploy cancelled.");
        return Err(Exit(1).into());
    }
    Ok(())
}

/// Scan only included deployment files. Any finding, including a failed
/// read, blocks unattended publication unless the scan was explicitly skipped.
pub async fn preflight(args: &Args, dir: &Path, files: &[FileEntry]) -> Result<()> {
    if args.flag("skip-secrets-scan") || files.is_empty() {
        return Ok(());
    }
    let level = Level::parse(args.get("scan-level"), false);
    let status = ui::StatusDisplay::new();
    status.update("Scanning for secrets...");
    let dir = dir.to_owned();
    let entries = files.to_vec();
    let report = tokio::task::spawn_blocking(move || scan_files(&dir, entries, level)).await?;
    if report.count() == 0 {
        if !args.flag("non-interactive") {
            status.update(format!(
                "Scanned {} files ({} skipped as binary). No secrets detected.",
                report.scanned, report.skipped
            ));
        }
        return Ok(());
    }
    status.clear();
    display(args, &report, true)?;
    review(&report, can_read_key(args), &mut |prompt| {
        crate::config::prompt::confirm(prompt, false)
    })
}

#[cfg(test)]
mod tests;
