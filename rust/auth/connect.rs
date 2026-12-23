use std::{
    io::{self, IsTerminal, Write},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use qrcode::{
    QrCode,
    render::{Renderer, unicode::Dense1x2},
};
use rustic_applesauce::signers::{
    self, NostrConnectAppMetadata, NostrConnectSigner, NostrConnectSignerOptions, PrivateKeySigner,
    Signer as ApplesauceSigner, SignerError, build_signing_permissions,
};
use tokio::time::timeout;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use super::{Backend, BunkerInfo, BunkerUri, Signer};
use crate::{bunker, relay, ui::Logger};

const SIGNING_KINDS: &[u64] = &[0, 10002, 10063, 24242, 31990, 15128, 35128, 5128, 5];
const RECONNECT_LIMIT: Duration = Duration::from_secs(30);
const PAIRING_LIMIT: Duration = Duration::from_secs(120);
const LOGOUT_LIMIT: Duration = Duration::from_secs(2);

/// Decode a bunker invitation, including repeated, percent-encoded relay parameters.
pub fn parse_bunker_url(value: &str) -> Result<BunkerUri> {
    ensure!(
        value.starts_with("bunker://"),
        "Invalid bunker URL format. Must start with bunker://"
    );
    let url = Url::parse(value).context("Failed to parse bunker URL: invalid URL")?;
    ensure!(
        url.query_pairs().any(|(name, _)| name == "relay"),
        "Failed to parse bunker URL: missing relays"
    );
    signers::parse_bunker_uri(value).map_err(|error| anyhow!("Failed to parse bunker URL: {error}"))
}

/// Serialize a client key and NIP-46 connection information with the Applesauce TLV codec.
pub fn encode_nbunksec(info: &BunkerInfo) -> Result<String> {
    Ok(signers::encode_nbunksec(info)?)
}

/// Decode and validate a saved session. Errors never include the supplied credential.
pub fn decode_nbunksec(value: &str) -> Result<BunkerInfo> {
    ensure!(
        value.starts_with("nbunksec"),
        "Failed to decode nbunksec string: Not a valid nbunksec string. Must start with nbunksec"
    );
    let mut info = signers::decode_nbunksec(value)
        .map_err(|error| anyhow!("Failed to decode nbunksec string: {error}"))?;
    if info.relays.is_empty() {
        info.local_key.zeroize();
        info.secret.zeroize();
        anyhow::bail!("Invalid nbunksec: missing relays");
    }
    Ok(info)
}

pub(super) fn session(client: &NostrConnectSigner) -> Result<String> {
    let mut info = BunkerInfo {
        pubkey: client
            .remote()
            .context("Cant save bunker when its not setup")?,
        local_key: client.signer().secret_key_hex(),
        relays: client.relays(),
        secret: None,
    };
    let encoded = encode_nbunksec(&info);
    info.local_key.zeroize();
    encoded
}

// A NIP-46 auth_url can carry an approval token. It belongs only on the interactive
// terminal, never in the log file or redirected output.
fn approval_url(raw: &str) -> Result<Url, SignerError> {
    let url = Url::parse(raw).map_err(|_| SignerError::InvalidData)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(SignerError::InvalidData);
    }
    Ok(url)
}

fn auth_handler(terminal: bool) -> signers::AuthHandler {
    Arc::new(move |raw| {
        Box::pin(async move {
            let url = approval_url(&raw)?;
            if !terminal {
                return Err(SignerError::Rejected);
            }
            eprintln!("Approve this request in your browser: {url}");
            Ok(())
        })
    })
}

async fn new_client(mut options: NostrConnectSignerOptions) -> Result<NostrConnectSigner> {
    options.on_auth = Some(auth_handler(io::stderr().is_terminal()));
    let pool = relay::signer_pool().await?;
    Ok(NostrConnectSigner::new(pool, options)?)
}

async fn identify(client: NostrConnectSigner) -> Result<Signer> {
    let pubkey = timeout(RECONNECT_LIMIT, client.get_public_key())
        .await
        .context("signer.getPublicKey() timed out after 30 seconds")??;
    Ok(Signer {
        pubkey,
        backend: Backend::Remote(Arc::new(client)),
    })
}

pub(super) async fn from_url(value: &str) -> Result<Signer> {
    let invitation = parse_bunker_url(value)?;
    let client = new_client(NostrConnectSignerOptions {
        remote: Some(invitation.remote),
        relays: invitation.relays,
        bunker_secret: invitation.bunker_secret,
        ..Default::default()
    })
    .await?;
    client
        .connect(None, &[])
        .await
        .map_err(|error| anyhow!("Failed to connect to bunker: {error}"))?;
    identify(client).await
}

async fn reconnect(value: &str) -> Result<NostrConnectSigner> {
    let mut info = decode_nbunksec(value)?;
    // Session credentials are keyed by this client key. Never reuse the initial
    // invitation's authorization token, even in an older nbunksec carrying it.
    info.secret.zeroize();
    let local = Zeroizing::new(info.local_key);
    let signer = PrivateKeySigner::from_key(&local)?;
    let client = new_client(NostrConnectSignerOptions {
        remote: Some(info.pubkey),
        relays: info.relays,
        signer: Some(signer),
        ..Default::default()
    })
    .await?;
    timeout(RECONNECT_LIMIT, client.connect(None, &[]))
        .await
        .context("Bunker connection timeout after 30s")??;
    Ok(client)
}

async fn save_session(client: &NostrConnectSigner) -> Result<String> {
    let encoded = Zeroizing::new(session(client)?);
    bunker::store(&encoded).await
}

pub(super) async fn import(value: &str) -> Result<Signer> {
    let client = reconnect(value).await?;
    // A session that cannot be cached is still usable for this invocation.
    if save_session(&client).await.is_err() {
        Logger::new("nip46").warn("Failed to save bunker info.");
    }
    identify(client).await
}

/// Best-effort notification before removing credentials. Bound connection and RPC together.
pub async fn logout(value: &str) -> bool {
    timeout(LOGOUT_LIMIT, async {
        let client = reconnect(value).await?;
        client.logout(None).await;
        Ok::<(), anyhow::Error>(())
    })
    .await
    .is_ok_and(|result| result.is_ok())
}

fn pairing_message(uri: &str) -> String {
    let qr = match QrCode::new(uri) {
        Ok(code) => Renderer::<Dense1x2>::new(&code.to_colors(), code.width(), 2).build(),
        Err(error) => format!("Failed to generate QR code: {error}. Please copy the URI manually."),
    };
    format!(
        "Please scan the QR code with your NIP-46 compatible signer (e.g., mobile wallet):\n{qr}\n\
         Or copy-paste this URI: {uri}\nWaiting for Signer to connect (timeout in {}s)...",
        PAIRING_LIMIT.as_secs()
    )
}

fn clear_message(lines: usize, terminal: bool, debug: bool) -> String {
    if !terminal || debug {
        return String::new();
    }
    let clear = "\x1b[2K\x1b[B".repeat(lines);
    format!("\x1b[{lines}A{clear}\x1b[{lines}A")
}

async fn pairing_client(app_name: &str, relays: &[String]) -> Result<NostrConnectSigner> {
    new_client(NostrConnectSignerOptions {
        relays: relays.to_vec(),
        metadata: Some(NostrConnectAppMetadata {
            name: Some(app_name.to_owned()),
            permissions: Some(build_signing_permissions(SIGNING_KINDS)),
            ..Default::default()
        }),
        ..Default::default()
    })
    .await
}

/// Initiate a Nostr Connect pairing using a QR code or a copyable URI.
pub async fn initiate_nostr_connect(app_name: &str, relays: &[String]) -> Result<Signer> {
    let client = pairing_client(app_name, relays).await?;
    pair(client, PAIRING_LIMIT).await
}

// Keep the one-time pairing message on screen only while waiting for the
// mobile signer, including cancellation by a caller dropping the future.
struct PairingDisplay(String);

impl Drop for PairingDisplay {
    fn drop(&mut self) {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(self.0.as_bytes());
        let _ = stdout.flush();
    }
}

async fn pair(client: NostrConnectSigner, limit: Duration) -> Result<Signer> {
    // Include subscription startup in the deadline. Listening first also prevents
    // a fast mobile signer from racing us after scanning the QR code.
    timeout(limit, async {
        let uri = client
            .open()
            .await
            .and_then(|()| client.get_nostr_connect_uri())
            .map(Zeroizing::new)?;
        let message = Zeroizing::new(pairing_message(&uri));
        println!("{}", message.as_str());
        let _display = PairingDisplay(clear_message(
            message.lines().count(),
            io::stdout().is_terminal(),
            std::env::var("LOG_LEVEL").as_deref() == Ok("debug"),
        ));
        client.wait_for_signer().await
    })
    .await
    .with_context(|| format!("Connection timed out after {} seconds", limit.as_secs()))??;
    identify(client).await
}

#[cfg(test)]
pub(crate) mod tests;
