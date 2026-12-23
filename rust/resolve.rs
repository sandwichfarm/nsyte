//! Resolve project settings and public identities for read-only commands.

use anyhow::{Result, anyhow, bail};
use rustic_applesauce::helpers::{ensure_web_socket_url, npub_encode, relay_set};
use std::io::{self, IsTerminal};
use zeroize::Zeroizing;

use crate::{
    Args, Config, Exit, auth, bunker,
    config::{self, KeyChoice},
    ui,
};

mod discovery;
mod nip05;

pub use discovery::{
    discovery_or, discovery_relays, display_name, display_name_with_timeout, event_outboxes,
    metadata_relays, outboxes, profile, profile_name, user_servers,
};
pub use nip05::identifier;

fn comma_separated(input: &str) -> impl Iterator<Item = &str> {
    input.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// Default to secure WebSockets, even when a bare host includes a port.
pub fn normalize_relay(input: &str) -> Result<String> {
    let input = input.trim();
    if config::has_url_credentials(input) {
        bail!("Relay URLs must not contain credentials.");
    }
    let url = if input.contains("://") {
        ensure_web_socket_url(input)
    } else {
        ensure_web_socket_url(&format!("wss://{input}"))
    };
    url.ok()
        .filter(|url| url.starts_with("ws://") || url.starts_with("wss://"))
        .ok_or_else(|| anyhow!("Invalid relay URL: {}", ui::display_url(input)))
}

/// Normalize and deduplicate relay URLs. Reject the entire list on malformed input.
pub fn parse_relays_checked(input: &str) -> Result<Vec<String>> {
    let normalized = comma_separated(input)
        .map(normalize_relay)
        .collect::<Result<Vec<_>>>()?;
    Ok(relay_set(normalized))
}

/// Return the same diagnostic for invalid CLI values and interactive prompts.
pub fn validate_relay_input(input: &str) -> Result<()> {
    parse_relays_checked(input).map(drop)
}

/// Parse a list already validated by CLI dispatch. An invalid override must
/// never silently select default network targets.
pub fn parse_relays(input: &str) -> Vec<String> {
    parse_relays_checked(input).unwrap_or_default()
}

/// CLI options, including an explicit empty list, take precedence over project
/// settings. Projects without relays choose between discovery and broadcast.
pub fn relays(args: &Args, config: &Config, discovery: bool) -> Vec<String> {
    if let Some(value) = args.get("relays") {
        return parse_relays(value);
    }
    if !config.relays.is_empty() {
        return config.relays.clone();
    }
    if args.command != "get" {
        ui::Logger::new("resolver").info("No relays configured, using default relays.");
    }
    if discovery {
        discovery_relays()
    } else {
        crate::broadcast_relays()
    }
}

/// Blossom options preserve user ordering and duplicates. Commands decide
/// separately whether to append manifest or fallback servers.
pub fn servers(args: &Args, config: &Config) -> Vec<String> {
    match args.get("servers") {
        Some(value) => comma_separated(value).map(str::to_owned).collect(),
        None => config.servers.clone(),
    }
}

/// Encode a 32-byte public key for Nostr links and user-facing names.
pub fn npub(pubkey: &str) -> Result<String> {
    npub_encode(pubkey).ok_or_else(|| anyhow!("Invalid public key"))
}

/// Resolve the target author without requiring access to a configured bunker.
/// Explicit --pubkey selects an author independently of signing credentials.
pub async fn pubkey(args: &Args, config: &Config) -> Result<String> {
    let input = auth::input(args, config).await?;
    if let Some(key) = explicit_pubkey(args, input).await? {
        return Ok(key);
    }
    if let Some(key) = config.bunker_pubkey.as_ref().filter(|s| !s.is_empty()) {
        return Ok(key.clone());
    }

    let interactive = can_prompt(args, io::stdin().is_terminal());
    interactive_pubkey(interactive, config::choose_key, bunker::lookup).await
}

fn can_prompt(args: &Args, terminal: bool) -> bool {
    !matches!(args.command.as_str(), "get" | "download")
        && !args.flag("non-interactive")
        && terminal
}

async fn explicit_pubkey(
    args: &Args,
    input: Option<(String, Option<auth::Signer>)>,
) -> Result<Option<String>> {
    let input = input.map(|(secret, signer)| (Zeroizing::new(secret), signer));
    if let Some(value) = args.get("pubkey").filter(|s| !s.is_empty()) {
        return identifier(value)
            .await
            .map(Some)
            .map_err(|error| anyhow!("Failed to resolve pubkey from --pubkey parameter: {error}"));
    }
    let Some((secret, checked)) = input else {
        return Ok(None);
    };
    if auth::detect_secret(&secret).is_none() {
        bail!(
            "Invalid secret format in --sec. Expected nsec, nbunksec, bunker:// URL, or 64-character hex string."
        );
    }
    // A prompted secret may already have established a NIP-46 connection.
    let signer = match checked {
        Some(signer) => signer,
        None => auth::from_secret(&secret).await?,
    };
    Ok(Some(signer.pubkey().to_owned()))
}

async fn interactive_pubkey(
    interactive: bool,
    choose: impl AsyncFnOnce() -> Result<KeyChoice>,
    lookup: impl AsyncFnOnce(&str) -> Result<Option<String>>,
) -> Result<String> {
    if !interactive {
        bail!("No public key available. Provide --pubkey, --sec, or configure a bunker.");
    }
    let signer = match choose().await? {
        KeyChoice::Private(secret) => auth::from_secret(&secret).await?,
        KeyChoice::Existing(key) => {
            let Some(secret) = lookup(&key).await?.map(Zeroizing::new) else {
                bail!("Failed to obtain public key");
            };
            match auth::from_secret(&secret).await {
                Ok(signer) => signer,
                Err(error) => {
                    eprintln!(
                        "{}",
                        ui::red(format!("Error connecting to configured bunker: {error}"))
                    );
                    println!(
                        "{}",
                        ui::yellow("Try running 'nsyte bunker connect' again.")
                    );
                    bail!(Exit(1));
                }
            }
        }
        KeyChoice::NewBunker => {
            eprintln!(
                "{}",
                ui::yellow("Please use 'nsyte bunker connect' to connect to a new bunker.")
            );
            bail!(Exit(1));
        }
    };
    Ok(signer.pubkey().to_owned())
}

#[cfg(test)]
mod tests;
