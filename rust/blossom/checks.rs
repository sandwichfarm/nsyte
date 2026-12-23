use super::endpoint;
use crate::{Event, files, http, ui::Logger, unique};
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream};
use rand::seq::SliceRandom;
use reqwest::{
    Response, StatusCode,
    header::{ACCEPT, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, USER_AGENT},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::time::sleep;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlobInfo {
    pub size: Option<u64>,
    pub content_type: Option<String>,
}

impl BlobInfo {
    fn from_response(response: &Response) -> Self {
        let header = |name| response.headers().get(name)?.to_str().ok();
        // For HEAD the length of the *body* is always zero. Read the metadata header.
        Self {
            size: header(CONTENT_LENGTH).and_then(|value| value.parse().ok()),
            content_type: header(CONTENT_TYPE).map(str::to_owned),
        }
    }
}

const FAILURE_LIMIT: usize = 3;
static FAILURES: LazyLock<Mutex<HashMap<String, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Probe availability for browse/status. Missing blobs are healthy server responses.
/// Stop querying a server after three consecutive exhausted retry sequences.
pub async fn head(server: &str, hash: &str) -> Result<BlobInfo> {
    let url = endpoint(server, hash)?;
    ensure!(
        FAILURES
            .lock()
            .unwrap()
            .get(server)
            .copied()
            .unwrap_or_default()
            < FAILURE_LIMIT,
        "Skipping server {server} due to too many previous failures"
    );
    let mut attempt = 0;
    loop {
        let response = http()
            .head(url.clone())
            .timeout(Duration::from_secs(5 + 2 * attempt))
            .header(CACHE_CONTROL, "no-cache")
            .header(USER_AGENT, "nsyte-browser/1.0")
            .send()
            .await;
        let error = match response {
            Ok(response) if matches!(response.status(), StatusCode::OK | StatusCode::NOT_FOUND) => {
                FAILURES.lock().unwrap().remove(server);
                ensure!(response.status() == StatusCode::OK, "HTTP 404");
                return Ok(BlobInfo::from_response(&response));
            }
            Ok(response) => {
                let status = response.status();
                if status.as_u16() < 500 && attempt < 2 {
                    bail!("HTTP {}", status.as_u16());
                }
                anyhow::anyhow!("HTTP {}", status.as_u16())
            }
            Err(error) => error.into(),
        };
        if attempt == 2 {
            *FAILURES
                .lock()
                .unwrap()
                .entry(server.to_owned())
                .or_default() += 1;
            return Err(error);
        }
        let wait = (1000 << attempt) + rand::random::<u64>() % 1000;
        Logger::new("browse-loader").debug(format!(
            "Failed to check {server}/{hash} (attempt {}/3): {error}. Retrying in {wait}ms",
            attempt + 1
        ));
        sleep(Duration::from_millis(wait)).await;
        attempt += 1;
    }
}

/// Check up to three mirrors concurrently for one file.
pub async fn available(servers: &[String], hash: &str) -> Vec<String> {
    stream::iter(servers)
        .map(|server| async move { head(server, hash).await.ok().map(|_| server.clone()) })
        .buffer_unordered(3)
        .filter_map(std::future::ready)
        .collect()
        .await
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobCheck {
    pub hash: String,
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HashVerification {
    pub hash: String,
    pub expected_hash: String,
    pub valid: bool,
    pub download_time: u64,
    pub file_size: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCheck {
    pub url: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub response_time: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob_checks: Option<Vec<BlobCheck>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash_verification: Option<HashVerification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_checked: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_found: Option<usize>,
}

async fn check_blob(server: &str, hash: &str) -> BlobCheck {
    let status = match endpoint(server, hash) {
        Ok(url) => http()
            .head(url)
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()
            .map(|response| response.status().as_u16()),
        Err(_) => None,
    };
    BlobCheck {
        hash: hash.to_owned(),
        found: status == Some(200),
        status,
    }
}

async fn verify_blob(server: &str, expected: &str) -> HashVerification {
    let started = Instant::now();
    let data = async {
        let response = http()
            .get(endpoint(server, expected).ok()?)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.bytes().await.ok()
    }
    .await;
    let download_time = started.elapsed().as_millis() as u64;
    let (hash, file_size) = data
        .map(|bytes| (files::hash(&bytes), bytes.len() as u64))
        .unwrap_or_default();
    HashVerification {
        valid: hash == expected,
        hash,
        expected_hash: expected.to_owned(),
        download_time,
        file_size,
    }
}

async fn check_server(server: &str, hashes: &[String]) -> ServerCheck {
    let started = Instant::now();
    let base = server.trim_end_matches('/');
    let url = if base.starts_with("http://") || base.starts_with("https://") {
        base.to_owned()
    } else {
        format!("https://{base}")
    };
    let response = http()
        .get(&url)
        .header(ACCEPT, "application/json")
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    let mut result = ServerCheck {
        url: server.to_owned(),
        response_time: started.elapsed().as_millis() as u64,
        ..Default::default()
    };
    // A Blossom server need not serve an index page. Only 5xx means unavailable.
    let error = match response {
        Ok(response) if response.status().as_u16() >= 500 => {
            Some(format!("Server error: {}", response.status().as_u16()))
        }
        Ok(_) => None,
        Err(error) if error.is_timeout() => Some("Timeout (5s)".into()),
        Err(error) if error.is_connect() => Some("Connection failed".into()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(message) = error {
        Logger::new("blossom-checker").debug(format!("Failed to check {server}: {message}"));
        result.error = Some(message);
        return result;
    }

    result.available = true;
    if !hashes.is_empty() {
        let mut checks = Vec::new();
        for hash in hashes.iter().take(20) {
            checks.push(check_blob(&url, hash).await);
        }
        let found: Vec<_> = checks.iter().filter(|check| check.found).collect();
        result.files_checked = Some(checks.len());
        result.files_found = Some(found.len());
        let sample = found.choose(&mut rand::thread_rng());
        if let Some(check) = sample {
            result.hash_verification = Some(verify_blob(&url, &check.hash).await);
        }
        result.blob_checks = Some(checks);
    }
    result
}

/// Diagnostic probes are independent of the browse circuit breaker and include timings.
pub async fn check_servers(servers: &[String], events: &[Event]) -> Vec<ServerCheck> {
    let hashes = unique(
        events
            .iter()
            .flat_map(|event| event.values("x"))
            .filter(|hash| hash.len() == 64),
    );
    let mut checks = Vec::new();
    for server in servers {
        checks.push(check_server(server, &hashes).await);
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn verification_failures_report_the_expected_hash_without_inventing_a_digest() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        for url in [server.as_str(), "invalid server"] {
            let hash = "ab".repeat(32);
            let result = verify_blob(url, &hash).await;
            assert_eq!(result.expected_hash, hash);
            assert!(result.hash.is_empty());
            assert!(!result.valid);
            assert_eq!(result.file_size, 0);
        }
    }
}
