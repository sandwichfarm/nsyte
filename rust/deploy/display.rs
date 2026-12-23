//! Deploy-specific output. Formatting primitives and terminal state are shared
//! with the other CLI commands.

use super::{Deployment, upload::FileResult};
use crate::{
    Config,
    files::Scan,
    manifest,
    relay::Receipt,
    resolve,
    ui::{self, Logger, ProgressData, ProgressRenderer, cyan, gray, green, red, yellow},
};
use anyhow::Result;
use std::{collections::BTreeMap, time::Instant};

pub(super) fn configuration(deploy: &Deployment<'_>, name: &str, interactive: bool) {
    let args = deploy.args;
    let name = ui::safe_text(name);
    let relays = deploy
        .relays
        .iter()
        .map(|s| ui::display_url(s))
        .collect::<Vec<_>>();
    let servers = deploy
        .config
        .servers
        .iter()
        .map(|s| ui::display_url(s))
        .collect::<Vec<_>>();
    let config = &deploy.config;
    let site = config
        .id
        .as_ref()
        .map_or_else(|| "Root site".to_owned(), |id| format!("Named site: {id}"));
    let force = args.flag("force");
    let sync = args.flag("sync");
    let concurrency = args.get("concurrency").unwrap_or("4");
    let fallback = config.fallback.as_deref().filter(|path| !path.is_empty());
    if interactive {
        println!("{}", ui::title("Deployment Configuration"));
        println!("{}", ui::config_value("User", name, false));
        println!("{}", ui::config_value("Site Type", site, false));
        println!(
            "{}",
            ui::config_value("Relays", ui::relay_list(&relays), false)
        );
        println!(
            "{}",
            ui::config_value("Servers", ui::relay_list(&servers), false)
        );
        println!("{}", ui::config_value("Force Upload", force, !force));
        println!("{}", ui::config_value("Sync Servers", sync, !sync));
        println!(
            "{}",
            ui::config_value(
                "Concurrency",
                concurrency
                    .parse::<serde_json::Number>()
                    .map(serde_json::Value::Number)
                    .unwrap_or_else(|_| concurrency.into()),
                concurrency == "4"
            )
        );
        println!(
            "{}\n",
            ui::config_value(
                "404 Fallback",
                ui::safe_text(fallback.unwrap_or("none")),
                fallback.is_none()
            )
        );
    } else if !args.flag("non-interactive") {
        println!("{}", cyan(format!("User: {name}")));
        println!("{}", cyan(format!("Site Type: {site}")));
        println!("{}", cyan(format!("Relays: {}", relays.join(", "))));
        println!("{}", cyan(format!("Servers: {}", servers.join(", "))));
        let marker = if concurrency == "4" { " (default)" } else { "" };
        println!("{}", cyan(format!("Concurrency: {concurrency}{marker}")));
        if force {
            println!("{}", yellow("Force Upload: true"));
        }
        if sync {
            println!("{}", yellow("Sync Servers: true"));
        }
        if let Some(path) = fallback {
            println!("{}", cyan(format!("404 Fallback: {}", ui::safe_text(path))));
        }
        if deploy.publishes_metadata() {
            let kinds = if let Some(value) = args.get("handler-kinds") {
                value
                    .split(',')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                config
                    .app_handler
                    .as_ref()
                    .and_then(|a| a["kinds"].as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_f64)
                    .map(|kind| (kind as u16).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let kinds = if kinds.is_empty() { "none" } else { &kinds };
            println!(
                "{}",
                cyan(format!("Publish App Handler: true (kinds: {kinds})"))
            );
        }
    }
}

pub(super) fn scanned(deploy: &Deployment<'_>, scan: &Scan) {
    let log = Logger::new("deploy");
    if !scan.ignored.is_empty() {
        let msg = format!(
            "Ignored {} files/directories based on .nsyte-ignore rules (or default ignores).",
            scan.ignored.len()
        );
        if deploy.interactive() {
            log.info(msg);
        } else {
            println!("{}", yellow(msg));
        }
        if deploy.args.flag("verbose") {
            for path in &scan.ignored {
                log.debug(format!("  Ignored: {path}"));
            }
        }
    }
    if scan.files.is_empty() {
        let msg = "No files to upload after ignore rules.";
        if deploy.interactive() {
            deploy.status.success(msg);
        } else {
            println!("{}", yellow(msg));
        }
        if deploy.publishes_metadata() {
            log.info("Proceeding with publish operations as requested despite no files to upload.");
        }
    } else {
        let msg = format!("Found {} files to process for upload.", scan.files.len());
        if deploy.interactive() {
            deploy.status.update(msg);
        } else {
            println!("{}", green(msg));
        }
    }
}

pub(super) fn gateways(config: &Config, key: &str) -> Result<()> {
    let (label, identifier) = if let Some(id) = &config.id {
        (
            format!("{}{id}", manifest::encode_pubkey_base36(key)?),
            manifest::naddr(key, id)?,
        )
    } else {
        let npub = resolve::npub(key)?;
        (npub.clone(), npub)
    };
    println!(
        "{}",
        green("\nThe nsite is now available on any nsite gateway, for example:")
    );
    for gateway in &config.gateway_hostnames {
        println!(
            "{}",
            ui::blue(ui::underline(format!("https://{label}.{gateway}/")))
        );
    }
    println!("{}", green("\nYou can also run the command:"));
    println!(
        "{}",
        ui::magenta(ui::bold(format!("nsyte run {identifier}")))
    );
    Ok(())
}

pub(super) fn manifest(config: &Config, count: usize) {
    println!("{}", ui::section_header("Site Manifest Event (nostr)"));
    println!("{}", cyan("Creating site manifest event with:"));
    println!("{}", cyan(format!("  Files: {count}")));
    println!("{}", cyan(format!("  Relays: {}", config.relays.len())));
    println!("{}", cyan(format!("  Servers: {}", config.servers.len())));
    if let Some(source) = &config.source {
        println!("{}", cyan(format!("  Source: {}", ui::display_url(source))));
    }
    println!();
    if [&config.title, &config.description]
        .iter()
        .all(|value| value.as_deref().is_none_or(|s| s.trim().is_empty()))
    {
        println!(
            "{}",
            ui::dim("  Tip: Add title and description to your config for richer manifests:")
        );
        println!("{}", ui::dim("    nsyte config set title \"My Site\""));
        println!(
            "{}\n",
            ui::dim("    nsyte config set description \"My description\"")
        );
    }
}

pub(super) fn manifest_results(deploy: &Deployment<'_>, results: &[Receipt]) -> bool {
    if !results.is_empty() {
        println!("{}", ui::section_header("Relay Manifest Publish Results"));
        println!("{}\n", ui::relay_publish_results(results));
    }
    let accepted = results.iter().any(|receipt| receipt.ok);
    if accepted {
        println!(
            "{}",
            green("✓ Site manifest event successfully published to relays")
        );
        let site = deploy
            .config
            .id
            .as_ref()
            .map_or_else(|| "root site".to_owned(), |id| format!("{id} (named site)"));
        println!("{}\n", cyan(format!("  Site: {site}")));
    } else {
        deploy.status.error("Failed to publish site manifest event");
        println!(
            "{}",
            red("✗ Failed to publish site manifest event to relays")
        );
        println!(
            "{}",
            yellow("Files are uploaded but may not be immediately visible in the nsite.")
        );
        println!(
            "{}\n",
            yellow("Try running the deploy command again to republish the manifest.")
        );
    }
    accepted
}

pub(super) struct Report<'a> {
    pub files: &'a [FileResult],
    pub servers: &'a [String],
    pub errors: &'a [(String, String)],
    pub data: &'a ProgressData,
    pub started: Instant,
    pub force: bool,
    pub sync: bool,
    pub compact: bool,
}

impl Report<'_> {
    pub fn print(&self, progress: &ProgressRenderer) {
        let total = self.files.len();
        let succeeded = self.files.iter().filter(|file| file.success()).count();
        let skipped = self.files.iter().filter(|file| file.skipped()).count();
        let size = ui::size(self.files.iter().map(|file| file.file.size).sum());
        let all = succeeded == total;
        let msg = if all {
            format!("{succeeded} files uploaded successfully ({size})")
        } else if succeeded > 0 {
            format!("{succeeded}/{total} files uploaded successfully ({size})")
        } else {
            "Failed to upload any files".to_owned()
        };
        println!();
        progress.complete(all, msg);
        println!();

        if !self.errors.is_empty() || !all {
            println!("{}", ui::section_header("Errors"));
            println!("{}", ui::bold(red("Errors")));
            for (file, error) in self.errors {
                self.file_error(file, error);
            }
            for file in self.files.iter().filter(|file| !file.success()) {
                self.file_error(&file.file.path, FAILURE);
            }
            println!();
        }
        if succeeded > 0 {
            println!("{}", ui::section_header("Blobs Upload Results (Blossom)"));
            if all {
                println!(
                    "{}",
                    green(format!("✓ All {succeeded} files successfully uploaded"))
                );
            } else {
                println!(
                    "{}",
                    yellow(format!(
                        "{succeeded}/{total} blobs uploaded, {} failed",
                        total - succeeded
                    ))
                );
            }
            self.files(skipped);
        }
        println!("{}", ui::section_header("Blossom Server Summary"));
        println!("{}", self.server_summary());
        let ratio = percent(succeeded, total);
        let overall =
            format!("Overall: {succeeded}/{total} blobs on at least one server ({ratio}%)");
        println!(
            "{}",
            match ratio {
                100 => green(overall),
                0 => red(overall),
                _ => yellow(overall),
            }
        );
        if self.force {
            println!(
                "{}",
                cyan(format!(
                    "Force: {total} files re-uploaded to {} servers",
                    self.servers.len()
                ))
            );
        } else if self.sync {
            println!(
                "{}",
                cyan(format!(
                    "Sync: {skipped} already on all servers, {} backfilled",
                    succeeded - skipped
                ))
            );
        }
        println!();
    }

    fn file_error(&self, file: &str, error: &str) {
        let file = ui::safe_text(file);
        let error = ui::safe_text(ui::redact(error));
        if self.compact {
            println!("  [ERROR] file({file}): {error}");
        } else {
            println!("  {} {file}: {error}", red("✗"));
        }
    }

    fn files(&self, skipped: usize) {
        let legend = self
            .servers
            .iter()
            .enumerate()
            .map(|(index, server)| {
                let short = server
                    .strip_prefix("https://")
                    .or_else(|| server.strip_prefix("http://"))
                    .unwrap_or(server);
                let short = ui::display_url(short);
                format!(
                    "{} {short}",
                    ui::server_color(index, ui::server_symbol(index))
                )
            })
            .collect::<Vec<_>>()
            .join("  ");
        println!("{legend}\n");
        for file in self.files.iter().filter(|f| f.success() && !f.skipped()) {
            let indicators = file
                .servers
                .iter()
                .enumerate()
                .map(|(index, result)| {
                    if result.error.is_none() {
                        ui::server_color(index, ui::server_symbol(index))
                    } else {
                        gray("·")
                    }
                })
                .collect::<String>();
            println!(
                "  {indicators} {} {}",
                ui::safe_text(&file.file.path),
                file_details(file)
            );
        }
        for file in self.files.iter().filter(|f| !f.success()) {
            println!(
                "  {} {} {} {}",
                red("·".repeat(self.servers.len())),
                red(ui::safe_text(&file.file.path)),
                file_details(file),
                red(format!("✗ {FAILURE}"))
            );
        }
        println!();
        if skipped > 0 {
            println!(
                "{}",
                ui::section_header("Skipped Blobs (Already on Servers)")
            );
            let plural = if skipped == 1 { "" } else { "s" };
            println!(
                "{}",
                gray(format!(
                    "{skipped} blob{plural} already present on all servers"
                ))
            );
            for file in self.files.iter().filter(|f| f.skipped()) {
                println!(
                    "  {} {} {}",
                    gray("⊘"),
                    gray(ui::safe_text(&file.file.path)),
                    file_details(file)
                );
            }
            println!();
        }
    }

    pub(super) fn server_summary(&self) -> String {
        if self.servers.is_empty() {
            return "No server results available".to_owned();
        }
        let mut rows = vec![];
        let mut details = vec![];
        let mut compact = vec![];
        for (index, server) in self.servers.iter().enumerate() {
            let stats = &self.data.server_progress[server];
            let server = ui::display_url(server);
            let mut retries = 0;
            let mut errors = BTreeMap::new();
            for file in self.files {
                let result = &file.servers[index];
                retries += result.retries;
                if let Some(error) = &result.error {
                    *errors.entry(error.as_str()).or_insert(0usize) += 1;
                }
            }
            let mut parts = vec![];
            if stats.failed > 0 {
                parts.push(format!("{} failed", stats.failed));
            }
            if retries > 0 {
                parts.push(format!("{retries} retries"));
            }
            let success = stats.completed;
            let total = stats.total;
            if self.compact {
                parts.insert(
                    0,
                    format!("{server}: {success}/{total} ({}%)", percent(success, total)),
                );
                compact.push(parts.join(", "));
                continue;
            }

            let status = if success == total {
                green("✓")
            } else if success == 0 {
                red("✗")
            } else {
                yellow("!")
            };
            if stats.failed > 0 {
                parts[0] = red(&parts[0]);
            }
            if retries > 0 {
                let last = parts.last_mut().unwrap();
                *last = yellow(&*last);
            }
            if let Some(end) = stats.finished_at {
                parts.push(ui::dim(format!(
                    "{}s",
                    end.saturating_duration_since(self.started).as_secs()
                )));
            }
            let mut ratio = ui::success_ratio(success, total);
            if !parts.is_empty() {
                ratio.push(' ');
                ratio.push_str(&parts.join(", "));
            }
            rows.push(vec![status, server, ratio]);
            details.push(error_lines(errors));
        }
        if self.compact {
            return compact.join(", ");
        }
        ui::table(&rows, 0)
            .lines()
            .zip(details)
            .map(|(row, detail)| format!("{row}{detail}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

const FAILURE: &str = "Failed to upload to any server";

fn file_details(result: &FileResult) -> String {
    let file = &result.file;
    let kind = file
        .content_type
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    format!("{} {}", gray(kind), gray(ui::size(file.size)))
}

fn percent(success: usize, total: usize) -> usize {
    (success * 100 + total / 2)
        .checked_div(total)
        .unwrap_or(100)
}

fn error_lines(errors: BTreeMap<&str, usize>) -> String {
    let mut list = errors.into_iter().collect::<Vec<_>>();
    list.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let multiple = list.len() > 1;
    let limit = if multiple { 60 } else { 50 };
    let mut lines = String::new();
    for (error, count) in list {
        if !multiple && error == "unknown error" {
            continue;
        }
        let error = ui::safe_text(ui::redact(error));
        let text = if error.chars().count() > limit {
            format!("{}...", error.chars().take(limit - 3).collect::<String>())
        } else {
            error
        };
        lines.push_str("\n     ");
        if multiple {
            lines.push_str(&yellow(format!("{count}× ")));
        }
        lines.push_str(&gray(text));
    }
    lines
}
