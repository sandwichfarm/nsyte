//! Trusted manifest discovery. Relay hints from the second pass never start
//! another search. The latest lookup only trusts hints in the winning event,
//! while the history lookup follows hints in every first-pass version.

use anyhow::Result;
use rustic_applesauce::helpers::{merge_relay_sets, npub_encode};
use serde_json::{Value, json};

use super::{Seen, display_relay, query, safe_text, sync};
use crate::{
    resolve,
    ui::{Logger, truncate_hash},
};

/// The publish targets include configured relays, NIP-65 outboxes and hints.
/// `manifest.relays` is narrower and reports the winning event's provenance.
#[derive(Clone, Debug)]
pub struct Trusted {
    pub manifest: Option<Seen>,
    pub relays: Vec<String>,
    pub outboxes: Vec<String>,
    pub manifest_relays: Vec<String>,
}

fn site_filter(pubkey: &str, name: Option<&str>) -> Value {
    match name {
        Some(id) if !id.is_empty() => json!({"authors": [pubkey], "kinds": [35128], "#d": [id]}),
        _ => json!({"authors": [pubkey], "kinds": [15128]}),
    }
}

// nsyte uses the higher ID for manifests tied on timestamp, independently
// of the lower-ID rule used for ordinary NIP-01 timelines.
fn sort_versions(events: &mut Vec<Seen>) {
    events.sort_unstable_by(|a, b| {
        b.event
            .created_at
            .cmp(&a.event.created_at)
            .then_with(|| b.event.id.cmp(&a.event.id))
    });
    events.dedup_by(|a, b| {
        if a.event.id != b.event.id {
            return false;
        }
        b.relays.append(&mut a.relays);
        b.relays.sort_unstable();
        b.relays.dedup();
        true
    });
}

async fn pass(relays: &[String], pubkey: &str, name: Option<&str>, history: bool) -> Vec<Seen> {
    let mut filter = site_filter(pubkey, name);
    if history {
        let mut events = sync(relays, filter).await.unwrap_or_default();
        sort_versions(&mut events);
        return events;
    }
    if relays.is_empty() {
        return Vec::new();
    }

    let log = Logger::new("nostr");
    let site = name
        .filter(|id| !id.is_empty())
        .map(|id| format!(" (site: {})", safe_text(id)))
        .unwrap_or_default();
    let author = truncate_hash(npub_encode(pubkey).as_deref().unwrap_or(pubkey));
    let sources: Vec<_> = relays.iter().map(|url| display_relay(url)).collect();
    log.debug(format!(
        "Fetching site manifest events for {author} from {}{site}",
        sources.join(" ")
    ));
    filter["limit"] = json!(1);
    match query(relays, filter).await {
        Ok(mut events) => {
            if events.is_empty() {
                log.warn(format!(
                    "No site manifest event found for {author} from {}{site}",
                    sources.join(", ")
                ));
            }
            sort_versions(&mut events);
            events.truncate(1);
            events
        }
        Err(error) => {
            log.error(format!("Error fetching manifest events: {error}"));
            Vec::new()
        }
    }
}

async fn discover(
    relays: &[String],
    pubkey: &str,
    name: Option<&str>,
    history: bool,
) -> (Trusted, Vec<Seen>) {
    let outboxes = resolve::outboxes(pubkey).await;
    let mut relays = merge_relay_sets(relays.iter().chain(&outboxes));
    let mut events = pass(&relays, pubkey, name, history).await;
    let manifest_relays =
        merge_relay_sets(events.iter().flat_map(|seen| seen.event.values("relay")));
    let additional: Vec<_> = manifest_relays
        .iter()
        .filter(|url| !relays.contains(url))
        .cloned()
        .collect();
    if !additional.is_empty() {
        events.extend(pass(&additional, pubkey, name, history).await);
        relays.extend(additional);
        sort_versions(&mut events);
    }
    let trusted = Trusted {
        manifest: None,
        relays,
        outboxes,
        manifest_relays,
    };
    (trusted, events)
}

/// Fetch the latest verified manifest and the complete two-pass relay set.
pub async fn trusted(relays: &[String], pubkey: &str, name: Option<&str>) -> Result<Trusted> {
    let (mut trusted, events) = discover(relays, pubkey, name, false).await;
    trusted.manifest = events.into_iter().next();
    Ok(trusted)
}

/// Fetch only the winning manifest and its observed sources.
pub async fn manifest(relays: &[String], pubkey: &str, name: Option<&str>) -> Result<Option<Seen>> {
    trusted(relays, pubkey, name)
        .await
        .map(|result| result.manifest)
}

/// Fetch all retrievable versions, including history on older hinted relays.
pub async fn manifests(relays: &[String], pubkey: &str, name: Option<&str>) -> Result<Vec<Seen>> {
    Ok(discover(relays, pubkey, name, true).await.1)
}
