//! Site deployment shared by deploy, upload and dpl.

mod context;
mod display;
mod upload;

#[cfg(test)]
mod tests;

use crate::config::prompt;
use crate::{
    Args, Config, Exit, FileEntry, Template,
    auth::Signer,
    dry_run, files, manifest, metadata, relay, resolve, scan,
    ui::{self, Logger, StatusDisplay},
};
use anyhow::{Context, Result, ensure};
use rustic_applesauce::helpers::relay_set;
use std::{io::IsTerminal, path::Path};

/// Preview unsigned events, or scan, synchronize and publish a live site.
pub async fn run(args: &Args) -> Result<()> {
    Logger::new("deploy").debug("Begin nsyte deployment");
    let folder = args.pos(0).context("Missing required argument: folder")?;
    ensure!(!folder.trim().is_empty(), "Folder path cannot be empty");
    match deploy_command(args, folder).await {
        Err(error) if !error.is::<Exit>() => {
            let reason = ui::safe_text(ui::redact(&error.to_string()));
            let message = format!("Deploy command failed: {reason}");
            StatusDisplay::new().error(&message);
            Logger::new("deploy").error(message);
            Err(Exit(1).into())
        }
        result => result,
    }
}

async fn deploy_command(args: &Args, folder: &str) -> Result<()> {
    let dir = std::path::absolute(folder)?;
    let status = StatusDisplay::new();
    let mut project = match context::Project::load(args).await {
        Ok(project) => project,
        Err(error) if error.is::<Exit>() => return Err(error),
        Err(error) => {
            let message = error.to_string();
            status.error(ui::redact(&message));
            let log = Logger::new("deploy");
            if let Some(invalid) = error.downcast_ref::<context::InvalidId>() {
                log.error(format!("dTag validation failed: {}", invalid.reason));
            } else if error.is::<context::CommandError>() {
                log.error(message);
            } else {
                log.error(format!("Configuration error: {message}"));
            }
            return Err(Exit(1).into());
        }
    };
    if args.flag("dry-run") {
        Logger::new("deploy").debug("Dry-run mode: scanning files and collecting event previews");
        let local = scan_folder(&dir, &status).await?;
        let previews = preview(args, &project.config, &local.files)?;
        return dry_run::show_with_files(args, &previews, None, local.files.len());
    }

    let signer = match project.signer(args).await {
        Ok(signer) => signer,
        Err(error) if error.is::<Exit>() => return Err(error),
        Err(error) => {
            status.error(format!("Signer: {}", ui::redact(&error.to_string())));
            Logger::new("deploy").error("Signer initialization failed.");
            return Err(Exit(1).into());
        }
    };
    let config = project.config;
    let key = signer.pubkey();
    status.update("Discovering user preferences...");
    let (name, outboxes) = tokio::join!(resolve::display_name(key), resolve::outboxes(key));
    let relays = relay_set(outboxes.iter().chain(&config.relays));
    let deploy = Deployment {
        args,
        signer,
        config,
        relays,
        status,
        select: (!args.flag("non-interactive")
            && ui::interactive()
            && std::io::stdin().is_terminal())
        .then_some(prompt::select as Menu),
    };
    deploy.status.clear();
    display::configuration(&deploy, &name, deploy.interactive());
    deploy.execute(&dir).await
}

async fn scan_folder(dir: &Path, status: &StatusDisplay) -> Result<files::Scan> {
    status.update(format!(
        "Scanning files in {}...",
        ui::file_path(&ui::safe_text(&dir.to_string_lossy()))
    ));
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || files::scan(&dir)).await?
}

fn report_fallback(args: &Args, config: &Config, local: &[FileEntry]) {
    let path = config.fallback.as_deref().filter(|value| !value.is_empty());
    if let Some(path) = path {
        let log = Logger::new("deploy");
        if let Some(entry) = manifest::fallback_file(local, Some(path)) {
            log.info(format!(
                "Found fallback file: {}",
                ui::safe_text(&entry.path)
            ));
        } else {
            let path = ui::safe_text(path);
            log.warn(format!(
                "Configured fallback file '{path}' not found in scanned files."
            ));
            if !args.flag("non-interactive") {
                println!(
                    "{}",
                    ui::yellow(format!(
                        "Warning: Fallback file '{path}' not found in scanned files. 404.html will not be created."
                    ))
                );
            }
        }
    }
}

fn preview(args: &Args, config: &Config, local: &[FileEntry]) -> Result<Vec<Template>> {
    report_fallback(args, config, local);
    let mapping = manifest::mappings(local, &[], config.fallback.as_deref());
    let mut events = vec![manifest::site(&mapping, config, args.timestamp())];
    events.extend(metadata::templates(args, config, "")?);
    Ok(events)
}

type Menu = fn(&str, &[&str]) -> Result<usize>;

struct Deployment<'a> {
    args: &'a Args,
    signer: Signer,
    config: Config,
    /// Operational relays include the author's outboxes. Only the configured
    /// recommendations are advertised in the site's relay tags.
    relays: Vec<String>,
    status: StatusDisplay,
    select: Option<Menu>,
}

impl Deployment<'_> {
    fn interactive(&self) -> bool {
        !self.args.flag("non-interactive") && ui::interactive()
    }

    fn publishes_metadata(&self) -> bool {
        // Live deploy historically gates the whole metadata phase on this
        // option. A dry-run always previews every individually requested kind.
        self.args.flag("publish-app-handler") || self.config.publish_app_handler
    }

    async fn execute(&self, dir: &Path) -> Result<()> {
        let local = scan_folder(dir, &self.status).await?;
        display::scanned(self, &local);
        if local.files.is_empty() && !self.publishes_metadata() {
            return Ok(());
        }
        self.status.clear();
        scan::preflight(self.args, dir, &local.files).await?;
        report_fallback(self.args, &self.config, &local.files);
        let remote = self.remote(&crate::broadcast_relays()).await;
        let Some(plan) = self.plan(&local.files, &remote)? else {
            return Ok(());
        };

        let result = self.transfer_and_publish(dir, plan, &local.files).await;
        if self.publishes_metadata() {
            self.publish_metadata(&resolve::metadata_relays()).await?;
        }
        if local.files.is_empty() && remote.is_empty() {
            Logger::new("deploy").info("No effective operations performed.");
        }
        display::gateways(&self.config, self.signer.pubkey())?;
        result.finish()
    }

    async fn remote(&self, broadcast: &[String]) -> Vec<FileEntry> {
        let force = self.args.flag("force");
        if force && !self.args.flag("sync") {
            Logger::new("deploy")
                .debug("Skipping remote file check because --force was provided without --sync");
            return vec![];
        }
        let label = self.config.id.as_ref().map_or_else(
            || "root site".to_owned(),
            |id| format!("named site \"{id}\""),
        );
        let reason = if force { " (required for sync)" } else { "" };
        self.status.update(format!(
            "Checking for existing files on remote relays ({label}){reason}..."
        ));
        let found = self.lookup(&self.relays).await;
        let found = if found.as_ref().is_ok_and(Vec::is_empty)
            && (self.args.flag("use-fallbacks") || self.args.flag("use-fallback-relays"))
        {
            self.status.update(
                "No files found on configured relays, retrying with default broadcast relays...",
            );
            let expanded = relay_set(self.relays.iter().chain(broadcast));
            self.lookup(&expanded).await
        } else {
            found
        };
        self.report_remote(found)
    }

    fn report_remote(&self, found: Result<Vec<FileEntry>>) -> Vec<FileEntry> {
        let remote = match found {
            Ok(files) => files,
            Err(error) => {
                let message = format!(
                    "Could not fetch remote file list: {error}. Proceeding as if no files exist remotely."
                );
                self.status.clear();
                println!("{}", ui::yellow(&message));
                Logger::new("deploy").warn(message);
                return vec![];
            }
        };
        if remote.is_empty() {
            let msg =
                ui::yellow("No existing remote file entries found (could be relay availability).");
            if self.interactive() {
                self.status.update(msg);
            } else {
                println!("{msg}");
            }
        } else {
            let msg = format!("Found {} existing remote file entries.", remote.len());
            if self.interactive() {
                self.status.success(msg);
            } else {
                println!("{}", ui::green(msg));
            }
        }
        remote
    }

    async fn lookup(&self, relays: &[String]) -> Result<Vec<FileEntry>> {
        // Pass the same identifier as the signed manifest. Otherwise a named
        // site can accidentally reuse the root site's path hashes.
        Ok(
            relay::manifest(relays, self.signer.pubkey(), self.config.id.as_deref())
                .await?
                .map(|seen| seen.event.files())
                .unwrap_or_default(),
        )
    }

    fn plan(&self, local: &[FileEntry], remote: &[FileEntry]) -> Result<Option<Plan>> {
        self.status.update("Comparing local and remote files...");
        let files::Comparison {
            mut to_transfer,
            mut existing,
            to_delete,
        } = files::compare(local, remote);
        let force = self.args.flag("force");
        let sync = self.args.flag("sync");
        let log = Logger::new("deploy");
        let unchanged = existing.len();
        if force && unchanged > 0 {
            log.info(format!(
                "--force enabled: re-uploading {unchanged} unchanged files."
            ));
            to_transfer.append(&mut existing);
        }
        let summary = ui::file_summary(to_transfer.len(), existing.len(), to_delete.len());
        if self.interactive() {
            self.status.success(summary);
        } else {
            println!("{}", ui::cyan(summary));
        }
        log.info(format!(
            "Comparison result: {} to upload, {unchanged} unchanged, {} to delete.",
            to_transfer.len(),
            to_delete.len()
        ));

        if sync && !existing.is_empty() {
            log.info(format!(
                "--sync enabled: checking {} existing files across all servers.",
                existing.len()
            ));
            to_transfer.append(&mut existing);
        }
        if !to_transfer.is_empty() || force || sync {
            return Ok(Some(Plan {
                files: to_transfer,
                force,
            }));
        }

        log.info("No new files to upload.");
        let action = if let Some(select) = self.select {
            let choice = select(
                "No new files detected. What would you like to do?",
                &[
                    "Sync to all servers (backfill missing blobs)",
                    "Force re-upload everything",
                    "Cancel",
                ],
            )?;
            Some(choice)
        } else {
            None
        };
        self.unchanged(action, existing)
    }

    fn unchanged(&self, action: Option<usize>, existing: Vec<FileEntry>) -> Result<Option<Plan>> {
        let log = Logger::new("deploy");
        match action {
            Some(0 | 1) => {
                let force = action == Some(1);
                log.info(if force {
                    "Forcing upload as requested by user."
                } else {
                    "Syncing files to all servers as requested by user."
                });
                self.status.update(if force {
                    "Forcing upload of all files..."
                } else {
                    "Syncing files to all servers..."
                });
                return Ok(Some(Plan {
                    files: existing,
                    force,
                }));
            }
            Some(_) => {
                log.info("Upload cancelled by user.");
                if !self.publishes_metadata() {
                    return Ok(None);
                }
            }
            None => {
                let message = "No new files to upload. Use --sync to backfill servers, --force to re-upload all.";
                eprintln!("{}", ui::red(message));
                log.error(message);
                if !self.publishes_metadata() {
                    return Err(Exit(1).into());
                }
                log.info(
                    "Continuing with metadata publishing operations despite no files to upload.",
                );
            }
        }
        Ok(Some(Plan {
            files: vec![],
            force: false,
        }))
    }

    async fn transfer_and_publish(
        &self,
        dir: &Path,
        plan: Plan,
        local: &[FileEntry],
    ) -> PhaseResult {
        let required = plan.files.len();
        let mut uploaded = vec![];
        let mut publish = !local.is_empty();
        if required > 0 {
            Logger::new("deploy").info("Processing files for upload...");
            match upload::send(self, dir, plan).await {
                Ok(files) => uploaded = files,
                Err(error) => {
                    let error = ui::safe_text(ui::redact(&error.to_string()));
                    let message = format!("Error during upload process: {error}");
                    self.status.error(&message);
                    Logger::new("deploy").error(message);
                    publish = false;
                }
            }
        }
        let result = if publish {
            let result = self.publish_manifest(local, &uploaded).await;
            if let Err(error) = &result {
                let error = ui::safe_text(ui::redact(&error.to_string()));
                Logger::new("deploy")
                    .error(format!("Error creating/publishing site manifest: {error}"));
                self.status
                    .error(format!("Failed to create/publish manifest: {error}"));
                println!("{}\n", ui::red(format!("✗ Error: {error}")));
            }
            Some(result)
        } else {
            None
        };
        PhaseResult {
            required,
            uploaded: uploaded.len(),
            published: result,
        }
    }

    async fn publish_manifest(&self, local: &[FileEntry], uploaded: &[FileEntry]) -> Result<bool> {
        let files = manifest::mappings(local, uploaded, self.config.fallback.as_deref());
        ensure!(!files.is_empty(), "No files with hashes to include");
        self.status.update("Creating site manifest event...");
        let mut config = self.config.clone();
        if config.source.as_deref().is_none_or(str::is_empty) {
            config.source = detect_source(tokio::process::Command::new("git")).await;
        }
        self.status.clear();
        display::manifest(&config, files.len());
        let event = self
            .signer
            .sign(&manifest::site(&files, &config, self.args.timestamp()))
            .await?;
        println!("{}", ui::green("✓ Site manifest event signed"));
        println!("{}\n", ui::cyan(format!("  Event ID: {}", event.id)));
        self.status.update("Publishing site manifest event...");
        let results = relay::publish(&self.relays, &event).await?;
        self.status.clear();
        Ok(display::manifest_results(self, &results))
    }

    async fn publish_metadata(&self, metadata_relays: &[String]) -> Result<()> {
        println!("{}", ui::section_header("Metadata Events Publish Results"));
        let filter = serde_json::json!({"kinds":[10002],"authors":[self.signer.pubkey()]});
        let discovered = relay::request(metadata_relays, filter, std::time::Duration::from_secs(5))
            .await
            .unwrap_or_default()
            .first()
            .map(|seen| resolve::event_outboxes(&seen.event))
            .unwrap_or_default();
        let relays = relay_set(self.relays.iter().chain(metadata_relays).chain(&discovered));
        metadata::publish(self.args, &self.config, &self.signer, &relays).await
    }
}

struct Plan {
    files: Vec<FileEntry>,
    force: bool,
}

struct PhaseResult {
    required: usize,
    uploaded: usize,
    published: Option<Result<bool>>,
}

impl PhaseResult {
    /// A partially replicated site is usable if at least one blob and its
    /// manifest were accepted. Metadata failures do not override this result.
    fn finish(self) -> Result<()> {
        let Self {
            required,
            uploaded,
            published,
        } = self;
        let error = match published {
            _ if required > 0 && uploaded == 0 => {
                "Deploy failed: no files were uploaded successfully.".to_owned()
            }
            Some(Err(error)) => {
                let error = ui::safe_text(ui::redact(&error.to_string()));
                format!("Deploy failed: manifest event could not be created ({error}).")
            }
            Some(Ok(false)) => "Deploy failed: manifest was not accepted by any relay.".to_owned(),
            _ => {
                if required > uploaded {
                    Logger::new("deploy").warn(format!(
                    "{} file(s) failed to upload, but manifest was published. Site may be partially available.",
                    required - uploaded
                ));
                }
                return Ok(());
            }
        };
        println!("{}", ui::red(format!("\n{error}")));
        Err(Exit(1).into())
    }
}

async fn detect_source(mut git: tokio::process::Command) -> Option<String> {
    let result = git
        .args(["remote", "get-url", "origin"])
        .output()
        .await
        .ok()?;
    result.status.success().then_some(())?;
    source_url(std::str::from_utf8(&result.stdout).ok()?.trim())
}

/// Auto-detection must never include embedded Git credentials in a public
/// manifest, terminal output or logs.
fn source_url(remote: &str) -> Option<String> {
    let remote = remote.strip_suffix(".git").unwrap_or(remote);
    let mut url = if let Some(ssh) = remote.strip_prefix("git@") {
        let (host, path) = ssh.split_once(':')?;
        if path.is_empty() {
            return None;
        }
        url::Url::parse(&format!("https://{host}/{path}")).ok()?
    } else {
        url::Url::parse(remote).ok()?
    };
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}
