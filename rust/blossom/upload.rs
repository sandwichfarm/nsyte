use super::{AUTH_KIND, AUTH_LIFETIME, authorization, encode_auth, endpoint};
use crate::{Event, FileEntry, Template, auth::Signer, http, now, ui::Logger};
use anyhow::{Result, anyhow, bail, ensure};
use reqwest::{
    RequestBuilder, Response, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE},
};
use std::time::Duration;
use tokio::time::{sleep, timeout};
use url::Url;

pub const UPLOAD_AUTH_BATCH_SIZE: usize = 20;
const MAX_RETRIES: usize = 3;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const SIGN_TIMEOUT: Duration = Duration::from_secs(15);
const BASE_DELAY_MS: u64 = 500;
const VERIFY_DELAY_MS: u64 = 300;

/// One file on one server. Retries count additional upload attempts, excluding HEAD probes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UploadResult {
    pub already_exists: bool,
    pub error: Option<String>,
    pub retries: usize,
}

fn should_retry(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500..)
}

// Signatures and HEAD probes get three total attempts with exponential backoff.
// Uploads have a separate, progress-visible retry loop with linear backoff.
async fn retry<T, F: Future<Output = Result<T>>>(
    label: &str,
    base_delay_ms: u64,
    mut run: impl FnMut(usize) -> F,
) -> Result<T> {
    let mut attempt = 0;
    loop {
        match run(attempt).await {
            Err(error) if attempt + 1 < MAX_RETRIES => {
                let wait = base_delay_ms << attempt;
                attempt += 1;
                Logger::new("upload").warn(format!(
                    "{label} attempt {attempt}/{MAX_RETRIES} failed: {error}. Retrying in {wait}ms..."
                ));
                sleep(Duration::from_millis(wait)).await;
            }
            result => return result,
        }
    }
}

async fn sign_with_retry<F: Future<Output = Result<Event>>>(
    label: &str,
    sign: impl Fn() -> F,
) -> Result<Event> {
    retry(label, BASE_DELAY_MS, |_| async {
        timeout(SIGN_TIMEOUT, sign())
            .await
            .map_err(|_| anyhow!("{label} timed out after {}ms", SIGN_TIMEOUT.as_millis()))?
    })
    .await
}

/// Return the complete Nostr authorization header for a batch of upload hashes.
pub async fn batch_auth(signer: &Signer, files: &[FileEntry]) -> Result<String> {
    ensure!(
        (1..=UPLOAD_AUTH_BATCH_SIZE).contains(&files.len()),
        "An upload authorization must cover 1 to {UPLOAD_AUTH_BATCH_SIZE} blobs"
    );
    let created_at = now();
    let mut tags = vec![vec!["t".into(), "upload".into()]];
    tags.extend(
        files
            .iter()
            .map(|file| vec!["x".into(), file.sha256.clone()]),
    );
    tags.push(vec![
        "expiration".into(),
        (created_at + AUTH_LIFETIME).to_string(),
    ]);
    tags.push(vec!["client".into(), "nsyte".into()]);
    let template = Template {
        kind: AUTH_KIND,
        created_at,
        tags,
        content: "Upload blobs via nsyte".into(),
    };
    let label = if let [file] = files {
        format!("sign upload auth for {:.8}...", file.sha256)
    } else {
        format!("sign batch upload auth for {} blobs", files.len())
    };
    let signed = sign_with_retry(&label, || signer.sign(&template)).await?;
    Ok(encode_auth(&signed))
}

async fn send(request: RequestBuilder, label: &str) -> Result<Response> {
    match request.timeout(FETCH_TIMEOUT).send().await {
        Err(error) if error.is_timeout() => {
            bail!("{label} timed out after {}ms", FETCH_TIMEOUT.as_millis())
        }
        result => Ok(result?),
    }
}

async fn exists(url: &Url, label: &str, verifying: bool) -> Result<bool> {
    let delay = if verifying {
        VERIFY_DELAY_MS
    } else {
        BASE_DELAY_MS
    };
    retry(label, delay, |attempt| async move {
        if verifying && attempt > 0 {
            sleep(Duration::from_millis(VERIFY_DELAY_MS * attempt as u64)).await;
        }
        let status = send(http().head(url.clone()), label).await?.status();
        if should_retry(status) {
            bail!("HTTP {}", status.as_u16());
        }
        Ok(status.is_success())
    })
    .await
}

enum Outcome {
    Existing,
    Stored,
    Rejected(String),
}

/// Transient failures are errors for the outer loop. A rejected request is final.
async fn upload_once(
    server: &str,
    bytes: &[u8],
    file: &FileEntry,
    auth: &str,
    force: bool,
) -> Result<Outcome> {
    let url = endpoint(server, &file.sha256)?;
    let path = &file.path;
    let log = Logger::new("upload");
    if !force {
        let label = format!("HEAD preflight {path} on {server}");
        log.debug(format!(
            "Checking if {path} ({}) already exists on {server}",
            file.sha256
        ));
        // A failed probe must not prevent a PUT to an otherwise working server.
        if exists(&url, &label, false).await.unwrap_or(false) {
            log.debug(format!(
                "File {path} ({}) already exists on {server}",
                file.sha256
            ));
            return Ok(Outcome::Existing);
        }
    } else {
        log.debug(format!(
            "Force mode: skipping HEAD preflight for {path} on {server}"
        ));
    }

    let content_type = if file.content_type.is_empty() {
        "application/octet-stream"
    } else {
        &file.content_type
    };
    // Derive the upload endpoint from the validated blob URL so both requests
    // use exactly the same origin, reverse proxy prefix and query string.
    let mut upload_url = url.clone();
    upload_url
        .path_segments_mut()
        .expect("HTTP URLs have path segments")
        .pop()
        .push("upload");
    let request = http()
        .put(upload_url)
        .header(AUTHORIZATION, authorization(auth)?)
        .header(CONTENT_TYPE, content_type)
        .body(bytes.to_vec());
    let response = send(request, &format!("PUT upload {path} to {server}")).await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let mut message = format!("HTTP {}", status.as_u16());
        if !body.is_empty() {
            message.push_str(": ");
            message.push_str(&body);
        }
        if should_retry(status) {
            bail!(message);
        }
        return Ok(Outcome::Rejected(message));
    }

    log.debug(format!(
        "Upload request succeeded for {path} to {server}, verifying storage..."
    ));
    let label = format!("verify HEAD {path} on {server}");
    ensure!(exists(&url, &label, true).await?, "Verification failed");
    log.debug(format!(
        "Upload verified: {path} is retrievable from {server}"
    ));
    Ok(Outcome::Stored)
}

/// Upload a pre-authorized blob. Notify the scheduler once when retrying starts and ends.
pub async fn upload_authorized(
    server: &str,
    bytes: &[u8],
    file: &FileEntry,
    auth: &str,
    force: bool,
    mut on_retry: impl FnMut(bool),
) -> UploadResult {
    let mut result = UploadResult::default();
    if auth.is_empty() {
        result.error = Some(format!(
            "No auth token found for blob {:.8}...",
            file.sha256
        ));
        return result;
    }

    let log = Logger::new("upload");
    log.debug(format!("Uploading file {} to {server}", file.path));
    loop {
        match upload_once(server, bytes, file, auth, force).await {
            Ok(Outcome::Existing) => result.already_exists = true,
            Ok(Outcome::Stored) => {}
            Ok(Outcome::Rejected(message)) => result.error = Some(message),
            Err(error) if result.retries < MAX_RETRIES => {
                if result.retries == 0 {
                    on_retry(true);
                }
                result.retries += 1;
                sleep(Duration::from_secs(result.retries as u64)).await;
                log.debug(format!(
                    "Retrying {} on {server} (attempt {}/{MAX_RETRIES}): {error}",
                    file.path, result.retries
                ));
                continue;
            }
            Err(error) => result.error = Some(error.to_string()),
        }
        break;
    }
    if result.retries > 0 {
        on_retry(false);
    }
    result
}

/// Sign and upload one file with preflight and availability verification.
pub async fn upload(server: &str, bytes: &[u8], file: &FileEntry, signer: &Signer) -> Result<()> {
    let auth = batch_auth(signer, std::slice::from_ref(file)).await?;
    let result = upload_authorized(server, bytes, file, &auth, false, |_| {}).await;
    if let Some(message) = result.error {
        bail!(message);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future::pending};

    #[tokio::test(start_paused = true)]
    async fn stalled_head_probes_get_three_timed_attempts() {
        let stalled = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/hash", stalled.local_addr().unwrap())).unwrap();
        let started = tokio::time::Instant::now();
        let error = exists(&url, "HEAD preflight", false).await.unwrap_err();
        assert_eq!(error.to_string(), "HEAD preflight timed out after 10000ms");
        assert!(started.elapsed() >= 3 * FETCH_TIMEOUT + Duration::from_millis(1500));
    }

    #[tokio::test(start_paused = true)]
    async fn signatures_retry_failed_requests_and_report_the_original_timeout_label() {
        let calls = Cell::new(0);
        let signed = sign_with_retry("upload", || async {
            calls.set(calls.get() + 1);
            ensure!(calls.get() == 3, "transient failure");
            Ok(Event::default())
        })
        .await
        .unwrap();
        assert_eq!(signed, Event::default());
        assert_eq!(calls.get(), 3);

        let error = sign_with_retry("sign batch", pending).await.unwrap_err();
        assert_eq!(error.to_string(), "sign batch timed out after 15000ms");
    }
}
