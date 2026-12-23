use super::{download_source, output_parent, site_type};
use crate::{Args, Exit, FileEntry, blossom, config, files, relay, resolve, ui};
use anyhow::{Result, bail, ensure};
use futures_util::future::join_all;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

const DEFAULT_OUTPUT: &str = "./downloads";
const BATCH_SIZE: usize = 3;

pub(super) async fn run(args: &Args) -> Result<()> {
    let config = config::load(args)?;
    let (owner, relays) = download_source(args, &config).await?;
    let servers = resolve::servers(args, &config);
    let output = args.get("output").unwrap_or(DEFAULT_OUTPUT);
    ensure!(!output.trim().is_empty(), "Output directory is required");
    let name = args.get("name").filter(|name| !name.is_empty());
    let site = site_type(name);
    let display = ui::bold(resolve::display_name(&owner).await);
    println!(
        "{}",
        ui::cyan(format!("Downloading files from {site} for: {display}"))
    );
    println!(
        "{}",
        ui::gray(format!("Using relays: {}", relays.join(", ")))
    );
    println!(
        "{}",
        ui::gray(format!("Using servers: {}", servers.join(", ")))
    );
    println!("{}", ui::gray(format!("Output directory: {output}")));
    println!("{}", ui::yellow("Fetching file list from relays..."));
    let mut files = relay::manifest(&relays, &owner, name)
        .await?
        .map(|seen| seen.event.files())
        .unwrap_or_default();
    if files.is_empty() {
        println!("{}", ui::yellow(format!("No files found for {site}.")));
        println!("{}", ui::gray("This could mean:"));
        println!("{}", ui::gray("- No files have been uploaded by this key"));
        println!("{}", ui::gray("- The relays don't have the file events"));
        println!("{}", ui::gray("- The public key is incorrect"));
        if name.is_some() {
            println!("{}", ui::gray("- The site identifier is incorrect"));
        }
        return Err(Exit(1).into());
    }
    files.sort_by(|left, right| files::path_order(&left.path, &right.path));
    println!(
        "{}",
        ui::green(format!("Found {} files to download.", files.len()))
    );
    let report = download_files(
        &files,
        &servers,
        Path::new(output),
        args.flag("overwrite"),
        args.flag("verbose"),
    )
    .await;
    println!("{}", report.summary());
    Ok(())
}

#[derive(Debug)]
enum Outcome {
    Saved(PathBuf),
    Skipped(PathBuf),
}

/// Keep the manifest order within each section, including when a later download finishes first.
#[derive(Default)]
struct Report {
    saved: Vec<String>,
    skipped: Vec<String>,
    failed: Vec<String>,
    directory: Option<PathBuf>,
}

/// Deno's path.join folds relative components in the saved-path display.
fn display_target(target: &Path) -> PathBuf {
    let mut path = PathBuf::new();
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if path.file_name().is_some() => {
                path.pop();
            }
            Component::ParentDir if path.has_root() => {}
            _ => path.push(part),
        }
    }
    path
}

impl Report {
    fn record(&mut self, file: &FileEntry, mut outcome: Result<Outcome>) {
        if let Ok(Outcome::Saved(target) | Outcome::Skipped(target)) = &mut outcome {
            *target = display_target(target);
            if self.saved.is_empty() && self.skipped.is_empty() && self.failed.is_empty() {
                self.directory = Some(output_parent(target).to_owned());
            }
        }
        // Unsafe paths can still appear in the failure report. Do not send control
        // characters from an untrusted manifest to the terminal.
        let path = ui::safe_text(&file.path);
        match outcome {
            Ok(Outcome::Saved(target)) => {
                self.saved.push(format!("   {path} → {}", target.display()))
            }
            Ok(Outcome::Skipped(_)) => self.skipped.push(format!(
                "   {path} (File already exists (use --overwrite to replace))"
            )),
            Err(error) => self.failed.push(format!("   {path}: {error}")),
        }
    }

    fn summary(&self) -> String {
        let mut lines = vec![
            ui::green("\n📁 Download Summary:"),
            ui::green(format!(
                "✅ Successfully downloaded: {} files",
                self.saved.len()
            )),
        ];
        if !self.skipped.is_empty() {
            lines.push(ui::yellow(format!(
                "⏭️  Skipped: {} files",
                self.skipped.len()
            )));
        }
        if !self.failed.is_empty() {
            lines.push(ui::red(format!("❌ Failed: {} files", self.failed.len())));
        }
        for (heading, entries) in [
            (ui::green("\n✅ Downloaded files:"), &self.saved),
            (ui::yellow("\n⏭️  Skipped files:"), &self.skipped),
            (ui::red("\n❌ Failed downloads:"), &self.failed),
        ] {
            if !entries.is_empty() {
                lines.push(heading);
                lines.extend(entries.iter().map(ui::gray));
            }
        }
        let directory = self
            .directory
            .as_deref()
            .unwrap_or(Path::new(DEFAULT_OUTPUT));
        lines.push(ui::cyan(format!(
            "\n📂 Files saved to: {}",
            directory.display()
        )));
        lines.join("\n")
    }
}

async fn download_files(
    files: &[FileEntry],
    servers: &[String],
    output: &Path,
    overwrite: bool,
    verbose: bool,
) -> Report {
    let progress = ui::ProgressRenderer::new(files.len(), &[]);
    progress.start();
    let mut report = Report::default();
    for batch in files.chunks(BATCH_SIZE) {
        let outcomes = join_all(
            batch
                .iter()
                .map(|file| single(file, servers, output, overwrite, verbose)),
        )
        .await;
        for (index, (file, outcome)) in batch.iter().zip(outcomes).enumerate() {
            report.record(file, outcome);
            progress.update(&ui::ProgressData {
                total: files.len(),
                completed: report.saved.len() + report.skipped.len(),
                failed: report.failed.len(),
                in_progress: batch.len() - index - 1,
                ..Default::default()
            });
        }
    }
    progress.complete(
        report.failed.is_empty(),
        format!(
            "Downloaded {} files, skipped {}, failed {}",
            report.saved.len(),
            report.skipped.len(),
            report.failed.len()
        ),
    );
    report
}

/// Recheck the untrusted path after network I/O. Use a sibling temporary file and atomic
/// installation so an interrupted download cannot truncate an existing file and concurrent
/// entries for the same path still honor the overwrite flag.
fn save(output: &Path, remote: &str, data: &[u8], overwrite: bool) -> Result<Outcome> {
    let target = files::safe_path(output, remote)?;
    let parent = target.parent().expect("safe file paths have a parent");
    std::fs::create_dir_all(parent)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".nsyte-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if overwrite {
            std::fs::metadata(&target).map_or(0o666, |m| m.permissions().mode() & 0o777)
        } else {
            0o666
        };
        builder.permissions(std::fs::Permissions::from_mode(mode));
    }
    let mut temporary = builder.tempfile_in(parent)?;
    temporary.write_all(data)?;
    install(temporary, target, overwrite)
}

/// Commit a complete download. A competing writer may have created the destination
/// since the existence check, but other filesystem errors must remain failures.
fn install(
    temporary: tempfile::NamedTempFile,
    target: PathBuf,
    overwrite: bool,
) -> Result<Outcome> {
    if overwrite {
        temporary.persist(&target)?;
    } else if let Err(error) = temporary.persist_noclobber(&target) {
        if error.error.kind() == ErrorKind::AlreadyExists && target.is_file() {
            return Ok(Outcome::Skipped(target));
        }
        return Err(error.into());
    }
    Ok(Outcome::Saved(target))
}

async fn single(
    file: &FileEntry,
    servers: &[String],
    output: &Path,
    overwrite: bool,
    verbose: bool,
) -> Result<Outcome> {
    let target = files::safe_path(output, &file.path)?;
    if !overwrite
        && tokio::fs::metadata(&target)
            .await
            .is_ok_and(|meta| meta.is_file())
    {
        return Ok(Outcome::Skipped(target));
    }
    let log = ui::Logger::new("download");
    for server in servers {
        let result = match blossom::download_from(server, &file.sha256).await {
            Ok(None) => continue,
            Ok(Some(bytes)) => {
                let output = output.to_owned();
                let path = file.path.clone();
                tokio::task::spawn_blocking(move || save(&output, &path, &bytes, overwrite)).await?
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(outcome) => {
                if verbose {
                    log.info(format!("Downloaded {} from {server}", file.path));
                }
                return Ok(outcome);
            }
            Err(error) if verbose => {
                log.debug(format!(
                    "Failed to download {} from {server}: {error}",
                    file.path
                ));
            }
            Err(_) => {}
        }
    }
    bail!(
        "Failed to download from any server (tried {} servers)",
        servers.len()
    )
}

#[cfg(test)]
mod tests;
