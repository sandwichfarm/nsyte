//! NIP-09 targets the manifest event ID, even when a single path is selected.
//! Blossom deletion is limited to the selected hashes on confirmed mirrors.
use std::{collections::BTreeSet, time::Duration};

use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use serde_json::json;
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

use super::{
    screen::clean,
    state::{File, State},
};
use crate::{auth::Signer, blossom, relay, remove, ui, unique};

pub(super) struct Report {
    removed: BTreeSet<String>,
    message: String,
    delay: Duration,
}

impl Report {
    pub fn apply(self, state: &mut State) -> Duration {
        state.deleting.clear();
        state.files.retain(|file| {
            if self.removed.contains(&file.event.id) {
                state.selected.remove(&file.path);
                false
            } else {
                true
            }
        });
        state.rebuild();
        state.status = self.message;
        self.delay
    }
}

fn counted(n: usize, name: &str) -> String {
    format!("{n} {name}{}", if n > 1 { "s" } else { "" })
}

pub(super) async fn execute(
    files: Vec<File>,
    signer: Signer,
    progress: watch::Sender<String>,
) -> Result<Report> {
    ensure!(!files.is_empty(), "No events found for selected files");
    ensure!(
        files.iter().all(|f| f.event.pubkey == signer.pubkey()),
        "Signing identity does not match the site owner"
    );
    let ids = unique(files.iter().map(|f| f.event.id.clone()));
    let relays = unique(files.iter().flat_map(|f| f.relays.iter().cloned()));
    ensure!(!relays.is_empty(), "No relays found for selected files");
    let blobs: BTreeSet<_> = files
        .iter()
        .flat_map(|file| file.servers.iter().map(|server| (server, &file.hash)))
        .collect();
    let mut deleted = 0;
    let mut errors = Vec::new();
    for (server, hash) in blobs {
        let host = server
            .split_once("://")
            .map_or(server.as_str(), |(_, host)| host);
        progress.send_replace(ui::cyan(format!("Deleting from {}...", clean(host))));
        let result = timeout(
            Duration::from_secs(30),
            blossom::delete(server, hash, &signer),
        )
        .await;
        match result {
            Ok(Ok(())) => deleted += 1,
            Ok(Err(err)) => errors.push(clean(&format!("{server}: {err}"))),
            Err(_) => errors.push(clean(&format!("{server}: Timeout after 30 seconds"))),
        }
    }

    progress.send_replace(ui::cyan("Creating delete event..."));
    let template = remove::delete_template(ids.iter().cloned(), crate::now()).await?;
    let request = signer.sign(&template).await?;
    progress.send_replace(ui::cyan(format!(
        "Publishing to {}...",
        counted(relays.len(), "relay")
    )));
    let receipts =
        relay::publish_with_progress(&relays, &request, Duration::from_secs(5), |receipt| {
            if !receipt.ok {
                errors.push(clean(&format!("{}: {}", receipt.relay, receipt.message)));
            }
        })
        .await?;
    let accepted = receipts.iter().filter(|r| r.ok).count();
    let reject_count = receipts.len() - accepted;
    let label = counted(files.len(), "file");
    if accepted == 0 {
        let prefix = if deleted > 0 {
            "Blossom deletion succeeded but relay deletion failed"
        } else {
            "Delete failed"
        };
        let text = format!(
            "{prefix}: All {} rejected deletion of {label}. {}",
            counted(reject_count, "relay"),
            errors.join(" • ")
        );
        return Ok(Report {
            removed: BTreeSet::new(),
            message: if deleted > 0 {
                ui::yellow(text)
            } else {
                ui::red(text)
            },
            delay: Duration::from_secs(5),
        });
    }
    let status = if errors.is_empty() {
        ui::green(format!("Deleted {label}. Verifying..."))
    } else {
        ui::yellow(format!(
            "Partial success: {} accepted, {reject_count} rejected. {}",
            counted(accepted, "relay"),
            errors.join(" • ")
        ))
    };
    progress.send_replace(status);
    sleep(Duration::from_secs(2)).await;
    progress.send_replace(ui::cyan("Verifying deletion..."));

    // Query the actual event IDs. A kind-1063 filter would never match a site manifest.
    let filter = json!({"ids": ids, "authors": [signer.pubkey()]});
    let checks = stream::iter(&relays)
        .map(|url| {
            relay::request(
                std::slice::from_ref(url),
                filter.clone(),
                Duration::from_secs(3),
            )
        })
        .buffered(5)
        .collect::<Vec<_>>()
        .await;
    // Every path in the same manifest shares one deletion result. A failed
    // check for any of its sources keeps all sibling paths in the browser.
    let mut removed: BTreeSet<_> = ids.into_iter().collect();
    let mut partial = 0;
    let mut remaining = 0;
    let mut unverified = 0;
    for file in &files {
        let mut found = 0;
        let mut unknown = false;
        for (url, check) in relays.iter().zip(&checks) {
            if !file.relays.contains(url) {
                continue;
            }
            match check {
                Ok(events) => {
                    found += usize::from(events.iter().any(|seen| seen.event.id == file.event.id))
                }
                Err(_) => unknown = true,
            }
        }
        if !unknown && !file.relays.is_empty() && found == 0 {
            continue;
        }
        removed.remove(&file.event.id);
        if unknown || file.relays.is_empty() {
            unverified += 1;
        } else if found < file.relays.len() {
            partial += 1;
        } else {
            remaining += 1;
        }
    }
    let (message, delay) = if unverified > 0 {
        (
            ui::yellow(format!(
                "Could not verify deletion of {}",
                counted(unverified, "file")
            )),
            5,
        )
    } else if partial > 0 {
        (
            ui::yellow(format!(
                "Warning: {} still on some relays",
                counted(partial, "file")
            )),
            5,
        )
    } else if remaining > 0 {
        (
            ui::red(format!(
                "Delete accepted but {} still exist on all relays",
                counted(remaining, "file")
            )),
            5,
        )
    } else if !errors.is_empty() {
        (
            ui::yellow(format!(
                "Verified: {} removed. {}",
                files.len(),
                errors.join(" • ")
            )),
            5,
        )
    } else {
        (ui::green(format!("Verified: {} removed", files.len())), 2)
    };
    Ok(Report {
        removed,
        message,
        delay: Duration::from_secs(delay),
    })
}
