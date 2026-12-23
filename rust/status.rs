//! Inspect the trusted site manifest, its relay history and Blossom availability.

mod propagation;
mod report;
#[cfg(test)]
mod tests;

pub use propagation::propagation;

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures_util::future::{join_all, try_join};
use rustic_applesauce::common::helpers::merge_blossom_servers;

use crate::{
    Args, Event, Exit, FileEntry, blossom, config,
    listing::{initial_relays, matches_filter, normalize_filter, site_type},
    manifest,
    relay::{self, Seen},
    resolve, ui,
};

type Output<'a> = dyn FnMut(String) + Send + 'a;

const BLOSSOM_CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// Store hints first so a server keeps its symbol across both sections and the file tree.
#[derive(Debug, Default)]
struct Servers {
    all: Vec<String>,
    hint_count: usize,
}

impl Servers {
    fn new(hints: &[String], user: &[String]) -> Result<Self> {
        let hints = merge_blossom_servers(hints)?;
        let all = merge_blossom_servers(hints.iter().chain(user))?;
        Ok(Self {
            all,
            hint_count: hints.len(),
        })
    }

    fn hints(&self) -> &[String] {
        &self.all[..self.hint_count]
    }

    fn additional(&self) -> &[String] {
        &self.all[self.hint_count..]
    }
}

struct CheckedFile {
    entry: FileEntry,
    /// Indices into Servers::all, in the order reported by the checks.
    available: Vec<usize>,
}

async fn check_files(entries: Vec<FileEntry>, servers: &[String]) -> Vec<CheckedFile> {
    if servers.is_empty() {
        return entries
            .into_iter()
            .map(|entry| CheckedFile {
                entry,
                available: Vec::new(),
            })
            .collect();
    }
    let indices: HashMap<_, _> = servers
        .iter()
        .enumerate()
        .map(|(i, url)| (url, i))
        .collect();
    // Give each file its own deadline. A hung mirror must not delay the other files.
    join_all(entries.into_iter().map(|entry| async {
        let found = tokio::time::timeout(
            BLOSSOM_CHECK_TIMEOUT,
            blossom::available(servers, &entry.sha256),
        )
        .await
        .unwrap_or_default();
        let available = found.iter().map(|server| indices[server]).collect();
        CheckedFile { entry, available }
    }))
    .await
}

/// Collect sources only after a successful lookup. An empty response gets a
/// site-specific diagnostic, while a transport error retains its original cause.
#[derive(Debug)]
struct SiteStatus {
    current: Event,
    history: Vec<Seen>,
    servers: Servers,
}

impl SiteStatus {
    async fn from_query(
        versions: Result<(Option<Seen>, Vec<Seen>)>,
        site: &str,
        output: &mut Output<'_>,
    ) -> Result<Self> {
        let (current, history) = versions?;
        let Some(current) = current else {
            output(ui::red(format!("No manifest event found for {site}")));
            return Err(Exit(1).into());
        };

        let hints = manifest::servers(&current.event);
        let user = resolve::user_servers(&current.event.pubkey).await;
        Servers::new(&hints, &user).map(|servers| Self {
            current: current.event,
            history,
            servers,
        })
    }
}

/// Report site status for a root or named site.
pub async fn run(args: &Args) -> Result<()> {
    match inspect(args, &mut |line| println!("{line}")).await {
        Err(error) if !error.is::<Exit>() => {
            let message = format!("Error checking site status: {error}");
            ui::Logger::new("error-utils").error(&message);
            Err(anyhow!(message))
        }
        result => result,
    }
}

async fn inspect(args: &Args, output: &mut Output<'_>) -> Result<()> {
    let config = config::load(args)?;
    let name = args
        .get("name")
        .or(config.id.as_deref())
        .filter(|id| !id.is_empty());
    let pubkey = resolve::pubkey(args, &config).await?;
    let relays = initial_relays(args, &config)?;
    if relays.is_empty() {
        output(ui::red("No relays configured and fallbacks disabled."));
        return Err(Exit(1).into());
    }

    let filter = normalize_filter(args.pos(0));
    let site = site_type(name);
    let display_name = resolve::display_name(&pubkey).await;
    output(ui::cyan(format!(
        "Checking status for {site} owned by {} on relays: {}",
        ui::bold(display_name),
        ui::display_urls(&relays)
    )));
    if let Some(path) = &filter {
        output(ui::cyan(format!(
            "Filtering by path: {}",
            ui::safe_text(path)
        )));
    }

    // Only the latest first-pass manifest can extend trust for the current site.
    // History may also follow hints from older versions.
    let versions = try_join(
        relay::manifest(&relays, &pubkey, name),
        relay::manifests(&relays, &pubkey, name),
    )
    .await;
    let SiteStatus {
        current,
        history,
        servers,
    } = SiteStatus::from_query(versions, &site, output).await?;
    if !servers.all.is_empty() {
        output(ui::gray(format!(
            "Checking {} blossom server(s)...",
            servers.all.len()
        )));
    }

    let mut files = check_files(current.files(), &servers.all).await;
    if let Some(path) = &filter {
        files.retain(|file| matches_filter(&file.entry.path, path));
    }
    output(report::render(
        &current,
        &history,
        &servers,
        &files,
        filter.as_deref(),
        args.flag("full"),
    ));
    Ok(())
}
