//! Sync manifests through the shared relay store, then check visible files first.
use std::{
    collections::{BTreeSet, HashMap, hash_map::Entry},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use futures_util::{StreamExt, stream};
use rustic_applesauce::helpers::relay_set;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::{
    screen::{Size, Terminal, clean},
    state::{File, Mode, State},
};
use crate::{
    Event, blossom,
    files::{IgnoreRules, path_order},
    listing,
    manifest::{NAMED_KIND, ROOT_KIND},
    relay::{self, Seen},
    resolve, ui,
};

pub(super) struct Site {
    pub name: Option<String>,
    pub title: String,
    pub count: usize,
    pub servers: Vec<String>,
}

impl Site {
    fn new(event: &Event) -> Self {
        let name =
            (event.kind == NAMED_KIND).then(|| event.tag("d").unwrap_or_default().to_owned());
        let title = event
            .tag("title")
            .filter(|s| !s.is_empty())
            .or(name.as_deref())
            .unwrap_or("Root Site");
        Self {
            title: clean(title),
            name,
            count: event
                .tags
                .iter()
                .filter(|t| t.first().is_some_and(|s| s == "path"))
                .count(),
            servers: server_tags(event),
        }
    }

    fn filter(&self, pubkey: &str) -> Value {
        if let Some(name) = &self.name {
            json!({"authors": [pubkey], "kinds": [NAMED_KIND], "#d": [name]})
        } else {
            json!({"authors": [pubkey], "kinds": [ROOT_KIND]})
        }
    }
}

fn server_tags(event: &Event) -> Vec<String> {
    event
        .values("server")
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(super) async fn sites(
    terminal: &mut Terminal<'_>,
    relays: &mut Vec<String>,
    pubkey: &str,
) -> Result<Vec<Site>> {
    let extra = terminal
        .wait(
            "Discovering user relays...",
            "Fetching kind 10002",
            resolve::outboxes(pubkey),
        )
        .await?;
    *relays = relay_set(relays.drain(..).chain(extra));
    let filter = json!({"authors": [pubkey], "kinds": [ROOT_KIND, NAMED_KIND]});
    let events = terminal
        .wait(
            "Fetching sites...",
            &format!("Querying {} relays", relays.len()),
            relay::sync(relays, filter),
        )
        .await?
        .unwrap_or_default();
    terminal.loading(
        "Processing sites...",
        &format!("{} manifest events found", events.len()),
    )?;
    let mut sites: Vec<_> = listing::latest_sites(&events)
        .into_iter()
        .map(Site::new)
        .collect();
    sites.sort_by_key(|s| s.name.is_some());
    Ok(sites)
}

pub(super) async fn files(
    terminal: &mut Terminal<'_>,
    relays: &[String],
    pubkey: &str,
    site: &Site,
    rules: &IgnoreRules,
) -> Result<Vec<File>> {
    let (progress, rx) = watch::channel(format!("0 / {} relays • 0 events loaded", relays.len()));
    let sync =
        relay::sync_with_progress(relays, site.filter(pubkey), |completed, total, loaded| {
            progress.send_replace(format!(
                "{completed} / {total} relays • {loaded} events loaded"
            ));
        });
    let events = terminal
        .wait_with_progress("Loading files from relays...", rx, sync)
        .await??;
    terminal.loading(
        "Processing files...",
        &format!("{} manifest events", events.len()),
    )?;
    let raw_count = events
        .iter()
        .flat_map(|seen| &seen.event.tags)
        .filter(|tag| path_tag(tag).is_some())
        .count();
    terminal.loading("Deduplicating files...", &format!("{raw_count} files"))?;
    let files = merge(events, rules, crate::now());
    terminal.loading("Extracting server list...", "Loading server preferences")?;
    terminal.loading(
        "Processing files...",
        &format!("{} unique files found", files.len()),
    )?;
    Ok(files)
}

fn path_tag(tag: &[String]) -> Option<(&str, &str)> {
    match tag {
        [kind, path, hash, ..] if kind == "path" && !path.is_empty() && !hash.is_empty() => {
            Some((path, hash))
        }
        _ => None,
    }
}

/// A manifest can have thousands of paths. Share the signed event across all rows.
pub(super) fn merge(events: Vec<Seen>, rules: &IgnoreRules, now: u64) -> Vec<File> {
    let mut files = HashMap::<String, File>::new();
    for seen in events {
        let event = Arc::new(seen.event);
        for (path, hash) in event.tags.iter().filter_map(|tag| path_tag(tag)) {
            let make_file = || File {
                path: path.into(),
                hash: hash.into(),
                event: Arc::clone(&event),
                relays: seen.relays.clone(),
                servers: Vec::new(),
                ignored: rules.ignored(path.trim_start_matches('/'), false),
            };
            match files.entry(path.to_owned()) {
                Entry::Vacant(slot) => {
                    slot.insert(make_file());
                }
                Entry::Occupied(mut slot) => {
                    let old = slot.get_mut();
                    if old.event.created_at.min(now) < event.created_at.min(now) {
                        *old = make_file();
                    } else {
                        for source in &seen.relays {
                            if !old.relays.contains(source) {
                                old.relays.push(source.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    let mut files: Vec<_> = files.into_values().collect();
    files.sort_by(|a, b| path_order(&a.path, &b.path).then_with(|| a.path.cmp(&b.path)));
    files
}

pub(super) enum Probe {
    Servers(Vec<String>),
    Checked {
        path: String,
        available: Vec<String>,
        checked: usize,
        total: usize,
    },
}

impl Probe {
    pub fn apply(self, state: &mut State, show_status: bool) {
        let idle = show_status
            && state.deleting.is_empty()
            && matches!(state.mode, Mode::List | Mode::Detail | Mode::Filter);
        let status = match self {
            Self::Servers(servers) => {
                state.servers = servers;
                if state.servers.is_empty() {
                    "Ready (no blossom servers)".into()
                } else {
                    "Checking blossom servers...".into()
                }
            }
            Self::Checked {
                path,
                available,
                checked,
                total,
            } => {
                // A verified deletion may have removed files while these HEADs were pending.
                if let Ok(i) = state.files.binary_search_by(|file| {
                    path_order(&file.path, &path).then_with(|| file.path.cmp(&path))
                }) {
                    state.files[i].servers = available;
                }
                if checked < total {
                    format!("Checking visible files... {checked}/{total}")
                } else {
                    "Ready".into()
                }
            }
        };
        if idle {
            state.status = ui::gray(status);
        }
    }
}

type Blob = (String, String);

pub(super) struct Checks {
    visible: Vec<Blob>,
    remaining: Vec<Blob>,
}

impl Checks {
    pub fn new(state: &State, size: Size) -> Self {
        let visible_indices: BTreeSet<_> = state
            .rows
            .iter()
            .skip(state.page_start(size))
            .take(size.page_size())
            .filter_map(|row| row.index)
            .collect();
        let mut visible = Vec::new();
        let mut remaining = Vec::new();
        for (i, file) in state.files.iter().enumerate() {
            let target = if visible_indices.contains(&i) {
                &mut visible
            } else {
                &mut remaining
            };
            target.push((file.path.clone(), file.hash.clone()));
        }
        Self { visible, remaining }
    }

    /// Scoped to one view. Dropping this future cancels outstanding checks on exit.
    pub async fn run(
        self,
        relays: &[String],
        pubkey: &str,
        servers: &[String],
        tx: mpsc::Sender<Probe>,
    ) {
        let mut servers = servers.to_owned();
        if servers.is_empty() {
            let filter = json!({"kinds": [10063], "authors": [pubkey], "limit": 10});
            if let Ok(events) = relay::request(relays, filter, Duration::from_secs(5)).await
                && let Some(latest) = events.first()
            {
                servers = server_tags(&latest.event);
            }
        }
        if tx.send(Probe::Servers(servers.clone())).await.is_err() || servers.is_empty() {
            return;
        }
        let total = self.visible.len();
        let mut checked = 0;
        for (files, concurrency) in [(self.visible, 5), (self.remaining, 2)] {
            let mut pending = stream::iter(files)
                .map(|(path, hash)| {
                    let servers = &servers;
                    async move { (path, blossom::available(servers, &hash).await) }
                })
                .buffer_unordered(concurrency);
            while let Some((path, available)) = pending.next().await {
                checked += 1;
                if tx
                    .send(Probe::Checked {
                        path,
                        available,
                        checked,
                        total,
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                if checked > total && (checked - total).is_multiple_of(2) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
}
