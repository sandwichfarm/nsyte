//! Blossom transfers and Nostr authorizations shared by the CLI and gateway.

mod checks;
mod upload;

#[cfg(test)]
mod tests;

pub use checks::{
    BlobCheck, BlobInfo, HashVerification, ServerCheck, available, check_servers, head,
};
pub use upload::{UPLOAD_AUTH_BATCH_SIZE, UploadResult, batch_auth, upload, upload_authorized};

use crate::{Event, Template, auth::Signer, files, http, now, ui::Logger};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{
    Response, StatusCode,
    header::{ACCEPT, AUTHORIZATION, HeaderValue},
};
use std::collections::HashMap;
use url::Url;

const AUTH_KIND: u16 = 24242;
const AUTH_LIFETIME: u64 = 3600;
const DELETE_AUTH_BATCH_SIZE: usize = 20;

/// Keep untrusted manifest hashes in one path segment, including for DELETE.
/// Allow base paths on self-hosted servers behind a reverse proxy.
fn endpoint(server: &str, segment: &str) -> Result<Url> {
    ensure!(
        !segment.is_empty()
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid Blossom blob hash"
    );
    let mut url = Url::parse(server)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "Invalid Blossom server URL"
    );
    url.path_segments_mut()
        .expect("HTTP URLs have path segments")
        .pop_if_empty()
        .push(segment);
    Ok(url)
}

// A signed Event consists entirely of JSON primitives and arrays. Blossom expects
// the standard padded alphabet, unlike the URL-safe Nostr web token format.
fn encode_auth(event: &Event) -> String {
    let json = serde_json::to_vec(event).expect("Nostr event fields are JSON primitives");
    format!("Nostr {}", STANDARD.encode(json))
}

fn authorization(value: &str) -> Result<HeaderValue> {
    let mut header = HeaderValue::from_str(value)?;
    header.set_sensitive(true);
    Ok(header)
}

/// Sign one token per group of up to twenty hashes, reusable across all servers.
pub async fn delete_auth(
    signer: &Signer,
    hashes: &[String],
    undeploy: bool,
) -> Result<HashMap<String, String>> {
    let mut tokens = HashMap::new();
    let log = Logger::new(if undeploy { "undeploy" } else { "delete" });
    let count = hashes.len().div_ceil(DELETE_AUTH_BATCH_SIZE);
    for (index, batch) in hashes.chunks(DELETE_AUTH_BATCH_SIZE).enumerate() {
        log.debug(format!(
            "Signing batch delete auth token {}/{count} for {} blobs",
            index + 1,
            batch.len()
        ));
        let created_at = now();
        let mut tags = vec![
            vec!["t".into(), "delete".into()],
            vec![
                "expiration".into(),
                (created_at + AUTH_LIFETIME).to_string(),
            ],
        ];
        tags.extend(batch.iter().map(|hash| vec!["x".into(), hash.clone()]));
        let content = if undeploy {
            "Delete blobs via nsyte undeploy"
        } else {
            "Delete blobs via nsyte"
        };
        let event = signer
            .sign(&Template {
                kind: AUTH_KIND,
                created_at,
                tags,
                content: content.into(),
            })
            .await?;
        let header = encode_auth(&event);
        for hash in batch {
            tokens.insert(hash.clone(), header.clone());
        }
    }
    log.info(format!(
        "Signed {count} batch delete auth token(s) for {} blobs",
        hashes.len()
    ));
    Ok(tokens)
}

/// Leave the HTTP response intact for the per-server delete and undeploy reports.
pub async fn delete_authorized(server: &str, hash: &str, auth: &str) -> Result<Response> {
    Ok(http()
        .delete(endpoint(server, hash)?)
        .header(AUTHORIZATION, authorization(auth)?)
        .send()
        .await?)
}

/// Delete one blob. Absence also satisfies the requested end state.
pub async fn delete(server: &str, hash: &str, signer: &Signer) -> Result<()> {
    let created_at = now();
    let event = signer
        .sign(&Template {
            kind: AUTH_KIND,
            created_at,
            tags: vec![
                vec!["t".into(), "delete".into()],
                vec!["x".into(), hash.into()],
                vec![
                    "expiration".into(),
                    (created_at + AUTH_LIFETIME).to_string(),
                ],
            ],
            content: String::new(),
        })
        .await?;
    let response = delete_authorized(server, hash, &encode_auth(&event)).await?;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_FOUND {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    bail!(
        "Failed to delete {hash} from {server}: {} {body}",
        status.as_u16()
    )
}

/// A missing or corrupt blob is a miss. Other failures can be reported by the caller.
pub async fn download_from(server: &str, hash: &str) -> Result<Option<Vec<u8>>> {
    let response = http()
        .get(endpoint(server, hash)?)
        .header(ACCEPT, "*/*")
        .send()
        .await?;
    let status = response.status();
    let log = Logger::new("download");
    if status == StatusCode::NOT_FOUND {
        log.debug(format!("File {hash} not found on server {server}"));
        return Ok(None);
    }
    if !status.is_success() {
        bail!(
            "HTTP {}: {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or_default()
        );
    }
    let bytes = response.bytes().await?;
    let actual = files::hash(&bytes);
    if actual != hash {
        log.debug(format!(
            "Hash mismatch from {server}: expected {hash:.16}..., got {actual:.16}..."
        ));
        return Ok(None);
    }
    Ok(Some(bytes.into()))
}

/// Try mirrors in the supplied order, releasing only verified bytes to callers.
pub async fn download(servers: &[String], hash: &str) -> Result<Vec<u8>> {
    for server in servers {
        if let Ok(Some(bytes)) = download_from(server, hash).await {
            return Ok(bytes);
        }
    }
    bail!(
        "Failed to download from any server (tried {} servers)",
        servers.len()
    )
}
