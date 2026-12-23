//! Native nsyte commands and shared application services.
mod cli;
mod model;
#[cfg(test)]
#[path = "../tests/terminal/pty.rs"]
mod test_pty;
pub use cli::{Args, run};
pub use model::{Config, Event, FileEntry, Template};

pub mod auth;
pub mod blossom;
pub mod browse;
pub mod bunker;
pub mod config;
pub mod deploy;
pub mod dry_run;
pub mod files;
pub mod gateway;
pub mod listing;
pub mod manifest;
pub mod metadata;
pub mod relay;
pub mod remove;
pub mod resolve;
pub mod scan;
pub mod status;
pub mod transfer;
pub mod ui;

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A command that has already displayed its diagnostic can return this exit status.
#[derive(Debug, thiserror::Error)]
#[error("command exited with status {0}")]
pub struct Exit(pub u8);

/// Seconds since the Unix epoch, for Nostr events.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Connection pool shared across lookups, preflight checks and transfers.
pub fn http() -> &'static reqwest::Client {
    static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(90))
            .user_agent(concat!("nsyte/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("failed to initialize HTTP client")
    });
    &HTTP
}

/// Preserve explicit ordering while removing duplicate relays or servers.
pub fn unique(iter: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    iter.into_iter()
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

pub const DISCOVERY_RELAYS: &[&str] = &[
    "wss://purplepag.es",
    "wss://user.kindpag.es",
    "wss://nos.lol",
    "wss://relay.damus.io",
    "wss://relay.primal.net",
];
pub const BROADCAST_RELAYS: &[&str] = &[
    "wss://relay.damus.io",
    "wss://nos.lol",
    "wss://nostr.wine",
    "wss://relay.snort.social",
    "wss://relay.nsite.lol",
];
pub const DEFAULT_SERVERS: &[&str] = &[
    "https://blossom.primal.net",
    "https://cdn.hzrd149.com",
    "https://cdn.sovbit.host",
    "https://cdn.nostrcheck.me",
    "https://nostr.download",
];

fn endpoints(override_list: Option<String>, defaults: &[&str]) -> Vec<String> {
    match override_list {
        Some(list) => unique(
            list.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from),
        ),
        None => defaults.iter().copied().map(String::from).collect(),
    }
}

/// Broadcast relay defaults, configurable for private deployments and local tests.
pub fn broadcast_relays() -> Vec<String> {
    endpoints(
        std::env::var("NSYTE_BROADCAST_RELAYS").ok(),
        BROADCAST_RELAYS,
    )
}

/// Blossom defaults, configurable independently of public relay discovery.
pub fn default_servers() -> Vec<String> {
    endpoints(std::env::var("NSYTE_DEFAULT_SERVERS").ok(), DEFAULT_SERVERS)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_endpoint_lists_can_be_overridden_or_disabled() {
        assert_eq!(endpoints(None, DEFAULT_SERVERS), DEFAULT_SERVERS);
        assert_eq!(
            endpoints(Some(" a, ,b, a ".into()), BROADCAST_RELAYS),
            ["a", "b"]
        );
        assert!(endpoints(Some("".into()), BROADCAST_RELAYS).is_empty());
        assert!(std::ptr::eq(http(), http()));
        assert!(now() > 0);
        let _ = (broadcast_relays(), default_servers());
    }
}
