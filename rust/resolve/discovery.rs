//! Cached profile, outbox, and Blossom server discovery.

use std::{env, sync::LazyLock, time::Duration};

use rustic_applesauce::helpers::{self, ensure_http_url};
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use super::{npub, parse_relays};
use crate::{DISCOVERY_RELAYS, Event, manifest, relay, ui};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const PROFILE_TIMEOUT: Duration = Duration::from_millis(500);
const METADATA_RELAYS: &[&str] = &["wss://user.kindpag.es", "wss://purplepag.es"];
static LOCAL: LazyLock<LocalRelay> = LazyLock::new(|| LocalRelay::new("ws://localhost:4869"));

fn discovery_override() -> Option<String> {
    env::var("NSYTE_DISCOVERY_RELAYS")
        .ok()
        .or_else(|| cfg!(test).then(String::new))
}

fn targets(defaults: &[&str], configured: Option<&str>) -> Vec<String> {
    match configured {
        Some(value) => parse_relays(value),
        None => defaults.iter().map(|&s| s.to_owned()).collect(),
    }
}

/// Apply the same network override to all implicit metadata requests. An
/// explicit empty string disables both remote and local discovery.
pub fn discovery_or(defaults: &[&str]) -> Vec<String> {
    targets(defaults, discovery_override().as_deref())
}

/// Relays used for profile, outbox, and Blossom list discovery.
pub fn discovery_relays() -> Vec<String> {
    discovery_or(DISCOVERY_RELAYS)
}

/// Additional directory relays for metadata publishing during deploy.
pub fn metadata_relays() -> Vec<String> {
    discovery_or(METADATA_RELAYS)
}

struct LocalRelay {
    url: String,
    available: OnceCell<bool>,
}

impl LocalRelay {
    fn new(url: &str) -> Self {
        Self {
            url: url.into(),
            available: OnceCell::new(),
        }
    }

    /// Probe NIP-11 once. An arbitrary HTTP server on the cache port should
    /// never receive relay subscriptions.
    async fn probe(&self) -> bool {
        let Ok(url) = ensure_http_url(&self.url) else {
            return false;
        };
        let Ok(response) = crate::http()
            .get(url)
            .header(reqwest::header::ACCEPT, "application/nostr+json")
            .timeout(PROFILE_TIMEOUT)
            .send()
            .await
        else {
            return false;
        };
        response.status().is_success()
            && response.json::<Value>().await.is_ok_and(|v| v.is_object())
    }

    async fn read(&self, filter: &Value) -> Option<Event> {
        if !*self.available.get_or_init(|| self.probe()).await {
            return None;
        }
        let seen = relay::first(
            std::slice::from_ref(&self.url),
            filter.clone(),
            Duration::from_secs(1),
        )
        .await;
        seen.ok().flatten().map(|value| value.event)
    }
}

/// Ask only for the requested replaceable kind. In particular, finding an
/// outbox must never wait for the user to have published a profile.
async fn load(
    pubkey: &str,
    kind: u16,
    timeout: Duration,
    local: Option<&LocalRelay>,
    relays: &[String],
) -> Option<Event> {
    if !helpers::is_hex_key(pubkey) {
        return None;
    }
    let filter = json!({"authors": [pubkey.to_ascii_lowercase()], "kinds": [kind], "limit": 1});
    if let Ok(seen) = relay::cached(filter.clone()).await
        && let Some(latest) = seen.into_iter().next()
    {
        return Some(latest.event);
    }
    // Cache-only reads need neither a timer nor a running network driver.
    if local.is_none() && relays.is_empty() {
        return None;
    }
    tokio::time::timeout(timeout, async {
        if let Some(cache) = local
            && let Some(event) = cache.read(&filter).await
        {
            return Some(event);
        }
        relay::first(relays, filter, timeout)
            .await
            .ok()
            .flatten()
            .map(|value| value.event)
    })
    .await
    .ok()
    .flatten()
}

async fn user_event(pubkey: &str, kind: u16, timeout: Duration) -> Option<Event> {
    let configured = discovery_override();
    let local = configured.is_none().then_some(&*LOCAL);
    let relays = targets(DISCOVERY_RELAYS, configured.as_deref());
    load(pubkey, kind, timeout, local, &relays).await
}

async fn profile_with_timeout(pubkey: &str, timeout: Duration) -> Option<Value> {
    let event = user_event(pubkey, 0, timeout).await?;
    helpers::get_profile_content(&(&event).into())
}

/// Fetch public profile content for gateway loading and empty-state pages.
pub async fn profile(pubkey: &str) -> Option<Value> {
    profile_with_timeout(pubkey, LOOKUP_TIMEOUT).await
}

/// Resolve current and legacy profile name fields in Applesauce order.
pub fn profile_name(profile: &Value) -> Option<String> {
    helpers::get_display_name(profile, None).filter(|name| !name.is_empty())
}

/// Format a user-facing name, falling back to the shortened npub.
pub async fn display_name(pubkey: &str) -> String {
    display_name_with_timeout(pubkey, PROFILE_TIMEOUT).await
}

/// Use a caller-supplied profile timeout, for example when listing bunkers.
pub async fn display_name_with_timeout(pubkey: &str, timeout: Duration) -> String {
    let Ok(encoded) = npub(pubkey) else {
        return ui::truncate_hash(pubkey);
    };
    let short = ui::truncate_hash(&encoded);
    let name = profile_with_timeout(pubkey, timeout)
        .await
        .as_ref()
        .and_then(profile_name);
    if let Some(name) = name {
        let mut name = ui::strip_ansi(&name);
        name.retain(|ch| !ch.is_control());
        if !name.is_empty() {
            return format!("{name} ({short})");
        }
    }
    short
}

/// Normalize unique write-enabled relays from a kind 10002 event.
pub fn event_outboxes(event: &Event) -> Vec<String> {
    helpers::get_outboxes(&event.into())
}

/// Resolve the author's outbox relays, with an empty list on missing metadata.
pub async fn outboxes(pubkey: &str) -> Vec<String> {
    let Ok(encoded) = npub(pubkey) else {
        return Vec::new();
    };
    let name = ui::truncate_hash(&encoded);
    let log = ui::Logger::new("nostr");
    match user_event(pubkey, 10002, LOOKUP_TIMEOUT).await {
        Some(event) => {
            let relays = event_outboxes(&event);
            log.debug(format!("Found {} outboxes for {name}", relays.len()));
            relays
        }
        None => {
            log.warn(format!("No outboxes found for {name}"));
            Vec::new()
        }
    }
}

/// Resolve the author's Blossom origins in the order published in kind 10063.
pub async fn user_servers(pubkey: &str) -> Vec<String> {
    user_event(pubkey, 10063, LOOKUP_TIMEOUT)
        .await
        .as_ref()
        .map(manifest::servers)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Template, auth, relay::mock::MockRelay, resolve::tests::PUBKEY};
    use tokio::net::TcpListener;

    #[test]
    fn discovery_defaults_and_overrides_are_ordered_and_can_be_disabled() {
        assert_eq!(targets(DISCOVERY_RELAYS, None), DISCOVERY_RELAYS);
        assert!(targets(DISCOVERY_RELAYS, Some("")).is_empty());
        assert_eq!(
            targets(
                METADATA_RELAYS,
                Some("ws://localhost:7000, localhost:8888,ws://localhost:7000/")
            ),
            ["ws://localhost:7000/", "wss://localhost:8888/"]
        );
        assert_eq!(metadata_relays(), discovery_or(METADATA_RELAYS));
        assert_eq!(discovery_relays(), discovery_or(DISCOVERY_RELAYS));
    }

    #[test]
    fn profile_compatibility_and_outbox_markers() {
        let metadata = json!({"display_name":" Alice ", "displayName":"Al", "name":"legacy"});
        assert_eq!(profile_name(&metadata).as_deref(), Some("Alice"));
        assert_eq!(
            profile_name(&json!({"displayName":"Al","name":"legacy"})).as_deref(),
            Some("Al")
        );
        assert_eq!(
            profile_name(&json!({"name":"legacy"})).as_deref(),
            Some("legacy")
        );
        for profile in [json!({"name": "  "}), json!({}), Value::Null] {
            assert_eq!(profile_name(&profile), None);
        }
        let event = Event {
            kind: 10002,
            tags: serde_json::from_value(json!([
                ["r", "wss://relay.example.com", "write"],
                ["r", "wss://RELAY.example.com/"],
                ["r", "wss://read.example.com", "read"],
                ["r", "wss://unknown.example.com", "other"],
                ["r", "ws://localhost:4869"],
                ["r", "https://not-a-relay.example.com"],
                ["r", "invalid"],
                ["r"],
                [],
                ["relay", "wss://ignored.example.com"]
            ]))
            .unwrap(),
            ..Default::default()
        };
        assert_eq!(
            event_outboxes(&event),
            ["wss://relay.example.com/", "ws://localhost:4869/"]
        );
    }

    #[tokio::test]
    async fn local_probe_and_remote_lookups_share_verified_cache_without_profile_side_effects() {
        let signer = auth::from_secret(&"11".repeat(32)).await.unwrap();
        let author = signer.pubkey();
        let outbox = signer
            .sign(&Template {
                kind: 10002,
                created_at: 20,
                tags: vec![vec![
                    "r".into(),
                    "wss://outbox.example.com".into(),
                    "write".into(),
                ]],
                ..Default::default()
            })
            .await
            .unwrap();
        let profile_event = signer.sign(&Template {
            kind: 0, created_at: 25,
            content: json!({"display_name":"\u{1b}[31mAlice\u{1b}[0m", "picture":"https://example.test/a.jpg", "website":"example.test"}).to_string(),
            ..Default::default()
        }).await.unwrap();
        let servers = signer
            .sign(&Template {
                kind: 10063,
                created_at: 30,
                tags: serde_json::from_value(json!([
                    ["server", "https://CDN.example.com/some/path?with=query"],
                    ["server", "malformed"],
                    ["server", "https://example.com"],
                    ["relay", "wss://ignored.example.com"]
                ]))
                .unwrap(),
                ..Default::default()
            })
            .await
            .unwrap();
        let cache = MockRelay::start(vec![outbox.clone()]).await;
        let local = LocalRelay::new(&cache.url());
        let remote = MockRelay::start(vec![profile_event.clone(), servers.clone()]).await;
        let relays = remote.relays();
        assert_eq!(
            load(author, 10002, LOOKUP_TIMEOUT, Some(&local), &relays).await,
            Some(outbox)
        );
        assert_eq!(local.available.get(), Some(&true));
        assert_eq!(outboxes(author).await, ["wss://outbox.example.com/"]);
        assert!(remote.frames().is_empty());
        let requests: Vec<_> = cache
            .frames()
            .into_iter()
            .filter(|frame| frame[0] == "REQ")
            .collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0][2]["authors"], json!([author]));
        assert_eq!(requests[0][2]["kinds"], json!([10002]));
        assert_eq!(requests[0][2]["limit"], 1);

        // A local miss is followed by the remote request. Later commands share
        // the cached event, including while discovery is disabled.
        assert_eq!(
            load(author, 0, LOOKUP_TIMEOUT, Some(&local), &relays).await,
            Some(profile_event)
        );
        assert_eq!(
            load(author, 10063, LOOKUP_TIMEOUT, None, &relays).await,
            Some(servers)
        );
        let content = profile(author).await.unwrap();
        assert_eq!(content["picture"], "https://example.test/a.jpg");
        assert_eq!(content["website"], "https://example.test");
        let short = ui::truncate_hash(&npub(author).unwrap());
        assert_eq!(display_name(author).await, format!("Alice ({short})"));
        assert_eq!(
            user_servers(author).await,
            ["https://cdn.example.com/", "https://example.com/"]
        );
        assert_eq!(
            remote
                .frames()
                .into_iter()
                .filter(|frame| frame[0] == "REQ")
                .count(),
            2
        );
        relay::close().await;
    }

    #[tokio::test]
    async fn metadata_cannot_clear_the_terminal_or_spoof_empty_names() {
        let signer = auth::from_secret(&"22".repeat(32)).await.unwrap();
        let event = signer
            .sign(&Template {
                kind: 0,
                created_at: 20,
                content: json!({"display_name": "\u{1b}[2J\u{1b}[H"}).to_string(),
                ..Default::default()
            })
            .await
            .unwrap();
        let relay = MockRelay::start(vec![event]).await;
        let author = signer.pubkey();
        assert!(
            load(author, 0, LOOKUP_TIMEOUT, None, &relay.relays())
                .await
                .is_some()
        );
        assert_eq!(
            display_name(author).await,
            ui::truncate_hash(&npub(author).unwrap())
        );
        relay::close().await;
    }

    #[test]
    fn cache_only_discovery_tolerates_an_unavailable_runtime() {
        use futures_util::FutureExt;
        // The relay cache is per Tokio runtime. An offline reader outside a
        // runtime should see a cache miss without setting up a network timeout.
        assert_eq!(
            load(PUBKEY, 0, LOOKUP_TIMEOUT, None, &[]).now_or_never(),
            Some(None)
        );
    }

    #[tokio::test]
    async fn non_successful_nip11_response_disables_local_subscriptions() {
        let relay = MockRelay::start(Vec::new()).await;
        // The fixture only serves NIP-11 at the root, so this path returns 404.
        let local = LocalRelay::new(&format!("{}missing", relay.url()));
        assert_eq!(
            load(PUBKEY, 0, LOOKUP_TIMEOUT, Some(&local), &[]).await,
            None
        );
        assert_eq!(local.available.get(), Some(&false));
        assert!(relay.frames().is_empty());
        relay::close().await;
    }

    #[tokio::test]
    async fn missing_invalid_and_unavailable_metadata_are_nonfatal() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unavailable = LocalRelay::new(&format!("ws://{}", listener.local_addr().unwrap()));
        drop(listener);
        assert!(!LocalRelay::new("not a url").probe().await);
        assert!(
            load(PUBKEY, 0, LOOKUP_TIMEOUT, Some(&unavailable), &[])
                .await
                .is_none()
        );
        assert_eq!(unavailable.available.get(), Some(&false));
        assert_eq!(profile("invalid").await, None);
        assert!(outboxes("invalid").await.is_empty());
        assert_eq!(display_name("invalid").await, "invalid");
        assert_eq!(display_name(PUBKEY).await, "npub1ye5...jscpknpr");
        assert!(user_servers(PUBKEY).await.is_empty());
        assert!(outboxes(PUBKEY).await.is_empty());
        relay::close().await;
    }
}
