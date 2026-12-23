//! Signing identity resolution for commands and NIP-46 sessions.
//!
//! The bunker public key identifies the peer. The key returned by
//! `get_public_key` identifies the author and may be different.

use std::{fmt, sync::Arc};

use anyhow::{Context, Result, anyhow, bail};
use rustic_applesauce::signers::{
    NostrConnectSigner, PrivateKeySigner, Signer as ApplesauceSigner,
};
use zeroize::Zeroizing;

use crate::{Args, Config, Event, Template, bunker, ui::Logger};

mod connect;
pub(crate) mod prompt;

pub use connect::{
    decode_nbunksec, encode_nbunksec, initiate_nostr_connect, logout, parse_bunker_url,
};
pub use rustic_applesauce::signers::{BunkerInfo, BunkerUri};

const INVALID_SECRET: &str =
    "Invalid secret format. Expected nsec, nbunksec, bunker:// URL, or 64-character hex string.";

#[derive(Clone)]
enum Backend {
    Local(PrivateKeySigner),
    Remote(Arc<NostrConnectSigner>),
}

/// A signing identity. Clones share a single remote session, released on last drop.
#[derive(Clone)]
pub struct Signer {
    pubkey: String,
    backend: Backend,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer").finish_non_exhaustive()
    }
}

impl Signer {
    /// Hex public key that will appear on signed events.
    pub fn pubkey(&self) -> &str {
        &self.pubkey
    }

    /// Public key of the NIP-46 service, if present.
    pub fn remote(&self) -> Option<String> {
        match &self.backend {
            Backend::Local(_) => None,
            Backend::Remote(client) => client.remote(),
        }
    }

    /// Export a paired client's session for secure storage without the one-time token.
    pub fn nbunksec(&self) -> Result<String> {
        match &self.backend {
            Backend::Local(_) => bail!("A local signer has no bunker session."),
            Backend::Remote(client) => connect::session(client),
        }
    }

    /// Sign a template exactly as supplied, including duplicate tags and the original timestamp.
    pub async fn sign(&self, template: &Template) -> Result<Event> {
        let signer: &dyn ApplesauceSigner = match &self.backend {
            Backend::Local(local) => local,
            Backend::Remote(client) => client.as_ref(),
        };
        // NostrConnectSigner checks both the returned template and the cached author
        // in addition to verifying the ID and signature.
        let event = signer.sign_event(template.into()).await?;
        event.try_into().context("Signed event has an invalid kind")
    }
}

/// Identify a supported input format. The signer validates key material and checksums later.
pub fn detect_secret(value: &str) -> Option<&'static str> {
    let value = value.trim();
    if value.starts_with("nbunksec1") {
        Some("nbunksec")
    } else if value.starts_with("nsec1")
        || (value.starts_with("NSEC1") && nostr::SecretKey::parse(value).is_ok())
    {
        Some("nsec")
    } else if value.starts_with("bunker://") {
        Some("bunker-url")
    } else if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some("hex")
    } else {
        None
    }
}

/// Load a local signing key or connect to a NIP-46 peer without consulting project config.
pub async fn from_secret(value: &str) -> Result<Signer> {
    let value = value.trim();
    match detect_secret(value) {
        Some("nsec" | "hex") => {
            let local = PrivateKeySigner::from_key(value)?;
            Ok(Signer {
                pubkey: local.public_key(),
                backend: Backend::Local(local),
            })
        }
        Some("nbunksec") => connect::import(value).await,
        Some("bunker-url") => connect::from_url(value).await,
        _ => bail!(INVALID_SECRET),
    }
}

/// Preserve any session opened by the interactive identity check.
pub(crate) async fn input(
    args: &Args,
    config: &Config,
) -> Result<Option<(String, Option<Signer>)>> {
    prompt::resolve(args, config, &mut prompt::read).await
}

/// Resolve only CLI-provided credentials. Public-key-only callers need no access to the keychain.
pub async fn secret(args: &Args, config: &Config) -> Result<Option<String>> {
    Ok(input(args, config).await?.map(|(value, _)| value))
}

/// Prefer an explicit secret, then prompted input, then the project's stored account.
pub async fn signer(args: &Args, config: &Config) -> Result<Signer> {
    signer_from_input(input(args, config).await?, config).await
}

/// Finish signer setup when a command has already handled the interactive prompt.
pub(crate) async fn signer_from_input(
    input: Option<(String, Option<Signer>)>,
    config: &Config,
) -> Result<Signer> {
    if let Some((value, checked)) = input {
        return explicit(value, checked).await;
    }
    let pubkey = config.bunker_pubkey.as_deref().unwrap_or_default();
    if pubkey.is_empty() {
        bail!(
            "No signing method provided. Please provide --sec with nsec, nbunksec, bunker URL, or hex key."
        );
    }
    Logger::new("auth").info(format!(
        "Using stored bunker for {}... from config",
        pubkey.chars().take(8).collect::<String>()
    ));
    stored(pubkey, bunker::lookup(pubkey).await).await
}

async fn stored(pubkey: &str, value: Result<Option<String>>) -> Result<Signer> {
    let Some(value) = value.map_err(stored_error)? else {
        bail!("No stored bunker found for pubkey {pubkey}. Please re-authenticate.");
    };
    let value = Zeroizing::new(value);
    connect::import(&value).await.map_err(stored_error)
}

fn stored_error(error: anyhow::Error) -> anyhow::Error {
    anyhow!("Failed to use stored bunker from config: {error}")
}

async fn explicit(value: String, checked: Option<Signer>) -> Result<Signer> {
    let value = Zeroizing::new(value);
    Logger::new("auth").info(match detect_secret(&value) {
        Some("nbunksec") => "Using NostrBunker (nbunksec from --sec) for signing...",
        Some("bunker-url") => "Using NIP-46 bunker URL (from --sec) for signing...",
        Some("nsec" | "hex") => "Using private key (from --sec) for signing...",
        _ => bail!(INVALID_SECRET),
    });
    // The prompt may already have consumed a one-use bunker authorization.
    if let Some(signer) = checked {
        return Ok(signer);
    }
    from_secret(&value)
        .await
        .map_err(|_| anyhow!("Failed to use secret from --sec parameter."))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use connect::tests::{with_rejecting_bunker, with_test_bunker};
