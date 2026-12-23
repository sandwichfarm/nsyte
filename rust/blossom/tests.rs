use super::*;
use crate::{FileEntry, auth};
use axum::{
    Router,
    body::to_bytes,
    extract::Request,
    http::{HeaderMap, Method},
    response::{IntoResponse, Response as Reply},
};
use std::{
    collections::VecDeque,
    future::IntoFuture,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, task::JoinHandle, time::advance};

const DATA: &[u8] = b"\x00\xff\x01 Blossom \n";
const TOKEN: &str = "Nostr test-token";

fn file() -> FileEntry {
    FileEntry {
        sha256: files::hash(DATA),
        path: "/dir/test.bin".into(),
        size: DATA.len() as u64,
        content_type: "application/test".into(),
    }
}

async fn signer() -> Signer {
    auth::from_secret(&"17".repeat(32)).await.unwrap()
}

/// Inspect authorization as received on the wire and verify the actual Nostr signature.
fn decode(value: &str) -> Event {
    let json = STANDARD
        .decode(value.strip_prefix("Nostr ").unwrap())
        .unwrap();
    let signed: nostr::Event = serde_json::from_slice(&json).unwrap();
    signed.verify().unwrap();
    let event: Event = serde_json::from_slice(&json).unwrap();
    assert_eq!(event.kind, 24242);
    assert_eq!(
        event.tag("expiration").unwrap(),
        (event.created_at + 3600).to_string()
    );
    event
}

struct Received {
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

struct Server {
    url: String,
    received: Arc<Mutex<Vec<Received>>>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn reply(status: u16) -> Reply {
    StatusCode::from_u16(status).unwrap().into_response()
}

impl Server {
    async fn statuses(statuses: &[u16]) -> Self {
        Self::new(statuses.iter().copied().map(reply)).await
    }

    async fn new(responses: impl IntoIterator<Item = Reply>) -> Self {
        let responses = Arc::new(Mutex::new(VecDeque::from_iter(responses)));
        let received = Arc::new(Mutex::new(Vec::new()));
        let records = Arc::clone(&received);
        let app = Router::new().fallback(move |request: Request| {
            let records = Arc::clone(&records);
            let responses = Arc::clone(&responses);
            async move {
                let (parts, body) = request.into_parts();
                let body = to_bytes(body, 1024).await.unwrap().to_vec();
                records.lock().unwrap().push(Received {
                    method: parts.method,
                    path: parts.uri.to_string(),
                    headers: parts.headers,
                    body,
                });
                responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected request")
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/blossom/", listener.local_addr().unwrap());
        let task = tokio::spawn(axum::serve(listener, app).into_future());
        Self {
            url,
            received,
            task,
        }
    }

    fn take(&self) -> Vec<Received> {
        std::mem::take(&mut self.received.lock().unwrap())
    }
}

// Advance in small steps so the local TCP stack has time to exchange packets between
// virtual deadlines. Tokio's automatic time jumps otherwise race socket readiness.
async fn accelerated<T>(operation: impl Future<Output = T>) -> T {
    let ticker = tokio::spawn(async {
        loop {
            tokio::task::yield_now().await;
            advance(Duration::from_millis(10)).await;
        }
    });
    let result = tokio::time::timeout(Duration::from_secs(120), operation).await;
    ticker.abort();
    result.expect("operation exceeded 120 virtual seconds")
}

#[test]
fn endpoints_keep_the_base_and_never_treat_a_manifest_hash_as_a_path() {
    for base in ["https://example.test/base", "https://example.test/base/"] {
        assert_eq!(
            endpoint(base, "a-b_0").unwrap().as_str(),
            "https://example.test/base/a-b_0"
        );
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a?b",
            "a#b",
            "%2f",
            "\\x",
            "https://other.test",
        ] {
            assert!(endpoint(base, bad).is_err());
        }
    }
    for server in ["bad host", "file:///tmp", "https://user@example.test"] {
        assert!(endpoint(server, "hash").is_err());
    }
    assert!(authorization(TOKEN).unwrap().is_sensitive());
    assert!(authorization("not\na header").is_err());
}

#[tokio::test]
async fn batch_headers_preserve_hash_order_action_expiration_and_client() {
    let signer = signer().await;
    let files: Vec<_> = (0..21)
        .map(|i| FileEntry {
            sha256: files::hash(&[i]),
            ..Default::default()
        })
        .collect();
    let hashes: Vec<_> = files.iter().map(|file| file.sha256.clone()).collect();
    assert!(batch_auth(&signer, &[]).await.is_err());
    assert!(batch_auth(&signer, &files).await.is_err());
    let upload = decode(&batch_auth(&signer, &files[..20]).await.unwrap());
    assert_eq!(upload.pubkey, signer.pubkey());
    assert_eq!(upload.content, "Upload blobs via nsyte");
    assert_eq!(upload.tags[0], ["t", "upload"]);
    assert_eq!(upload.values("x"), hashes[..20]);
    assert_eq!(upload.tags[21][0], "expiration");
    assert_eq!(upload.tags[22], ["client", "nsyte"]);

    assert!(delete_auth(&signer, &[], false).await.unwrap().is_empty());
    let tokens = delete_auth(&signer, &hashes, false).await.unwrap();
    assert_eq!(tokens.len(), 21);
    for hash in &hashes[..20] {
        assert_eq!(tokens[hash], tokens[&hashes[0]]);
    }
    let first = decode(&tokens[&hashes[0]]);
    assert_eq!(first.content, "Delete blobs via nsyte");
    assert_eq!(first.tags[0], ["t", "delete"]);
    assert_eq!(first.tags[1][0], "expiration");
    assert_eq!(first.values("x"), hashes[..20]);
    assert_eq!(first.tags.len(), 22);
    assert_eq!(decode(&tokens[&hashes[20]]).values("x"), hashes[20..]);
    let undeploy = delete_auth(&signer, &hashes[..1], true).await.unwrap();
    assert_eq!(
        decode(&undeploy[&hashes[0]]).content,
        "Delete blobs via nsyte undeploy"
    );
}

#[tokio::test]
async fn deletion_is_idempotent_and_preserves_failure_details_for_the_report() {
    let server = Server::new([
        reply(204),
        reply(404),
        (StatusCode::FORBIDDEN, "forbidden").into_response(),
        (StatusCode::CONFLICT, "still in use").into_response(),
    ])
    .await;
    let signer = signer().await;
    let hash = file().sha256;
    delete(&server.url, &hash, &signer).await.unwrap();
    delete(&server.url, &hash, &signer).await.unwrap();
    let error = delete(&server.url, &hash, &signer).await.unwrap_err();
    assert!(error.to_string().ends_with(": 403 forbidden"));
    let response = delete_authorized(&server.url, &hash, TOKEN).await.unwrap();
    assert_eq!(response.status(), 409);
    assert_eq!(response.text().await.unwrap(), "still in use");
    assert!(
        delete_authorized(&server.url, "../bad", TOKEN)
            .await
            .is_err()
    );
    let requests = server.take();
    assert_eq!(requests.len(), 4);
    for request in &requests[..3] {
        assert_eq!(request.method, Method::DELETE);
        assert_eq!(request.path, format!("/blossom/{hash}"));
        let event = decode(request.headers[AUTHORIZATION].to_str().unwrap());
        assert_eq!(event.content, "");
        assert_eq!(event.tags[0], ["t", "delete"]);
        assert_eq!(event.tags[1], ["x", hash.as_str()]);
        assert_eq!(event.tags[2][0], "expiration");
    }
    assert_eq!(requests[3].headers[AUTHORIZATION], TOKEN);
}

#[tokio::test]
async fn verified_downloads_distinguish_misses_from_errors_and_try_mirrors_in_order() {
    let server = Server::new([
        reply(404),
        "wrong".into_response(),
        reply(403),
        reply(500),
        reply(404),
        "tampered".into_response(),
        DATA.into_response(),
        reply(404),
        reply(404),
        reply(200),
    ])
    .await;
    let hash = file().sha256;
    assert_eq!(download_from(&server.url, &hash).await.unwrap(), None);
    assert_eq!(download_from(&server.url, &hash).await.unwrap(), None);
    let error = download_from(&server.url, &hash).await.unwrap_err();
    assert_eq!(error.to_string(), "HTTP 403: Forbidden");

    let mirrors: Vec<_> = (0..5).map(|i| format!("{}{i}", server.url)).collect();
    assert_eq!(download(&mirrors, &hash).await.unwrap(), DATA);
    let error = download(&mirrors[..2], &hash).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Failed to download from any server (tried 2 servers)"
    );
    assert!(download(&[], &hash).await.is_err());
    assert_eq!(
        download_from(&server.url, &files::hash(b"")).await.unwrap(),
        Some(vec![])
    );
    let requests = server.take();
    assert_eq!(requests.len(), 10);
    for (i, request) in requests[3..7].iter().enumerate() {
        assert_eq!(request.method, Method::GET);
        assert_eq!(request.path, format!("/blossom/{i}/{hash}"));
        assert_eq!(request.headers[ACCEPT], "*/*");
    }
}

#[tokio::test]
async fn upload_skips_existing_blobs_and_verifies_new_puts() {
    let signer = signer().await;
    let file = file();
    let server = Server::statuses(&[200, 404, 201, 200]).await;
    let skipped = upload_authorized(&server.url, DATA, &file, TOKEN, false, drop).await;
    assert_eq!(
        skipped,
        UploadResult {
            already_exists: true,
            ..Default::default()
        }
    );
    upload(&server.url, DATA, &file, &signer).await.unwrap();
    let requests = server.take();
    assert_eq!(requests.len(), 4);
    for request in [&requests[0], &requests[1], &requests[3]] {
        assert_eq!(request.method, Method::HEAD);
        assert_eq!(request.path, format!("/blossom/{}", file.sha256));
        assert!(request.headers.get(AUTHORIZATION).is_none());
    }
    let put = &requests[2];
    assert_eq!(put.method, Method::PUT);
    assert_eq!(put.path, "/blossom/upload");
    assert_eq!(put.headers["content-type"], "application/test");
    assert_eq!(put.body, DATA);
    let auth = decode(put.headers[AUTHORIZATION].to_str().unwrap());
    assert_eq!(auth.values("x"), [file.sha256]);
    assert_eq!(auth.pubkey, signer.pubkey());
}

#[tokio::test]
async fn force_only_bypasses_the_preflight_and_zero_byte_files_are_valid() {
    let server = Server::statuses(&[200, 204]).await;
    let entry = FileEntry {
        sha256: files::hash(b""),
        ..Default::default()
    };
    let stored = upload_authorized(&server.url, b"", &entry, TOKEN, true, drop).await;
    assert_eq!(stored, UploadResult::default());
    let requests = server.take();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, Method::PUT);
    assert_eq!(
        requests[0].headers["content-type"],
        "application/octet-stream"
    );
    assert!(requests[0].body.is_empty());
    assert_eq!(requests[1].method, Method::HEAD);
}

#[tokio::test]
async fn missing_auth_and_permanent_upload_rejections_are_never_retried() {
    let server = Server::new([
        reply(401),
        (StatusCode::FORBIDDEN, "forbidden").into_response(),
        reply(404),
        reply(400),
    ])
    .await;
    let entry = file();
    let missing = upload_authorized(&server.url, DATA, &entry, "", false, drop).await;
    assert_eq!(missing.retries, 0);
    assert_eq!(
        missing.error.unwrap(),
        format!("No auth token found for blob {:.8}...", entry.sha256)
    );
    let failure = upload_authorized(&server.url, DATA, &entry, TOKEN, false, drop).await;
    assert_eq!(failure.retries, 0);
    assert_eq!(failure.error.unwrap(), "HTTP 403: forbidden");
    let error = upload(&server.url, DATA, &entry, &signer().await)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "HTTP 400");
    assert_eq!(server.take().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn probe_retries_are_internal_and_failed_preflight_does_not_block_upload() {
    let server = Server::statuses(&[408, 429, 500, 201, 502, 503, 200]).await;
    let result = accelerated(upload_authorized(
        &server.url,
        DATA,
        &file(),
        TOKEN,
        false,
        drop,
    ))
    .await;
    assert_eq!(result, UploadResult::default());
    assert_eq!(server.take().len(), 7);
}

#[tokio::test(start_paused = true)]
async fn retry_progress_brackets_transient_failures_and_unverified_puts() {
    let server = Server::statuses(&[408, 429, 200, 404, 200, 200]).await;
    let mut progress = Vec::new();
    let result = accelerated(upload_authorized(
        &server.url,
        DATA,
        &file(),
        TOKEN,
        true,
        |retrying| progress.push(retrying),
    ))
    .await;
    assert_eq!(
        result,
        UploadResult {
            retries: 3,
            ..Default::default()
        }
    );
    assert_eq!(progress, [true, false]);
    let requests = server.take();
    assert_eq!(requests.len(), 6);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == Method::PUT)
            .count(),
        4
    );
}

#[tokio::test(start_paused = true)]
async fn later_permanent_rejection_stops_retries_and_exhaustion_returns_last_error() {
    let server = Server::statuses(&[500, 401, 502, 503, 504, 503]).await;
    let mut progress = Vec::new();
    for (expected, retries) in [("HTTP 401", 1), ("HTTP 503", 3)] {
        let result = accelerated(upload_authorized(
            &server.url,
            DATA,
            &file(),
            TOKEN,
            true,
            |active| progress.push(active),
        ))
        .await;
        assert_eq!(result.error.as_deref(), Some(expected));
        assert_eq!(result.retries, retries);
    }
    assert_eq!(progress, [true, false, true, false]);
    assert_eq!(server.take().len(), 6);
}

#[tokio::test(start_paused = true)]
async fn put_timeout_names_the_file_and_failed_server() {
    // Listen without accepting, so the HTTP request never gets a response.
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let result = accelerated(upload_authorized(&url, DATA, &file(), TOKEN, true, |_| {})).await;
    assert_eq!(result.retries, 3);
    assert_eq!(
        result.error.unwrap(),
        format!("PUT upload /dir/test.bin to {url} timed out after 10000ms")
    );
}

#[tokio::test]
async fn metadata_reads_head_headers_and_availability_only_includes_successful_servers() {
    let present = Server::new([
        Reply::builder()
            .header("content-type", "text/plain; charset=utf-8")
            .header("content-length", "123")
            .body(axum::body::Body::empty())
            .unwrap(),
        reply(200),
    ])
    .await;
    let missing = Server::statuses(&[404]).await;
    let limited = Server::statuses(&[429]).await;
    let info = head(&present.url, "hash").await.unwrap();
    assert_eq!(info.size, Some(123));
    assert_eq!(
        info.content_type.as_deref(),
        Some("text/plain; charset=utf-8")
    );
    let servers = vec![
        missing.url.clone(),
        present.url.clone(),
        limited.url.clone(),
    ];
    assert_eq!(
        available(&servers, "hash").await,
        std::slice::from_ref(&present.url)
    );
    assert!(available(&[], "hash").await.is_empty());
    assert_eq!(limited.take().len(), 1);
    assert_eq!(missing.take().len(), 1);
    let requests = present.take();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert_eq!(request.method, Method::HEAD);
        assert_eq!(request.headers["cache-control"], "no-cache");
        assert_eq!(request.headers["user-agent"], "nsyte-browser/1.0");
    }
}

#[tokio::test(start_paused = true)]
async fn consecutive_probe_failures_open_the_circuit_and_a_404_resets_it() {
    let statuses = [
        503, 200, // A retry succeeds.
        500, 500, 500, 500, 500, 500, // Two exhausted probes.
        404, // A missing blob resets the failure count.
        503, 503, 429, // A rate limit on the last attempt still exhausts one probe.
        503, 503, 503, 503, 503, 503, // Two more open the circuit.
    ];
    let server = Server::statuses(&statuses).await;
    let base = format!("{}failure-test", server.url);
    accelerated(async {
        assert!(head(&base, "ok").await.is_ok());
        for status in [500, 500, 404, 429, 503, 503] {
            let error = head(&base, "hash").await.unwrap_err();
            assert_eq!(error.to_string(), format!("HTTP {status}"));
        }
        let error = head(&base, "skipped").await.unwrap_err();
        assert!(error.to_string().contains("too many previous failures"));
    })
    .await;
    assert_eq!(server.take().len(), statuses.len());
}

fn x_event(hashes: &[String]) -> Event {
    Event {
        tags: hashes
            .iter()
            .map(|hash| vec!["x".into(), hash.clone()])
            .collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn diagnostics_test_only_twenty_unique_hashes_and_verify_one_available_blob() {
    let mut hashes = vec!["short".into(), file().sha256, file().sha256];
    hashes.extend((0..22).map(|i| files::hash(&[i])));
    let replies = [reply(404), reply(200)]
        .into_iter()
        .chain((0..19).map(|_| reply(404)))
        .chain([DATA.into_response()]);
    let server = Server::new(replies).await;
    let checks = check_servers(std::slice::from_ref(&server.url), &[x_event(&hashes)]).await;
    let result = &checks[0];
    assert!(result.available);
    assert_eq!(result.files_checked, Some(20));
    assert_eq!(result.files_found, Some(1));
    let verification = result.hash_verification.as_ref().unwrap();
    assert!(verification.valid);
    assert_eq!(verification.expected_hash, file().sha256);
    assert_eq!(verification.file_size, DATA.len() as u64);
    let report = serde_json::to_value(result).unwrap();
    assert_eq!(report["blobChecks"][0]["status"], 200);
    assert_eq!(report["blobChecks"][1]["found"], false);
    assert_eq!(report["hashVerification"]["hash"], file().sha256);
    assert!(report.get("error").is_none());
    let requests = server.take();
    assert_eq!(requests.len(), 22);
    assert_eq!(requests[0].method, Method::GET);
    assert_eq!(requests[0].headers[ACCEPT], "application/json");
    assert_eq!(requests[1].method, Method::HEAD);
    assert_eq!(requests[21].path, requests[1].path);
    assert_eq!(requests[21].method, Method::GET);
}

#[tokio::test]
async fn diagnostics_report_unavailable_servers_missing_blobs_and_invalid_content() {
    let server = Server::new([
        reply(503),
        reply(401),
        reply(200),
        reply(404),
        reply(200),
        reply(200),
        "wrong".into_response(),
        reply(200),
        reply(200),
        reply(403),
    ])
    .await;
    let urls = std::slice::from_ref(&server.url);
    let checks = check_servers(&[server.url.clone(), "bad host".into()], &[]).await;
    assert!(!checks[0].available);
    assert_eq!(checks[0].error.as_deref(), Some("Server error: 503"));
    assert!(!checks[1].available);
    assert!(checks[1].error.is_some());

    let checks = check_servers(urls, &[]).await;
    assert!(checks[0].available);
    assert!(checks[0].blob_checks.is_none());
    let events = [x_event(&[file().sha256, "/".repeat(64)])];
    let checks = check_servers(urls, &events).await;
    assert_eq!(checks[0].files_found, Some(0));
    assert!(checks[0].hash_verification.is_none());
    assert_eq!(checks[0].blob_checks.as_ref().unwrap()[1].status, None);

    let checks = check_servers(urls, &events).await;
    let verification = checks[0].hash_verification.as_ref().unwrap();
    assert!(!verification.valid);
    assert_eq!(verification.hash, files::hash(b"wrong"));
    let checks = check_servers(urls, &events).await;
    let verification = checks[0].hash_verification.as_ref().unwrap();
    assert!(!verification.valid);
    assert!(verification.hash.is_empty());
    assert_eq!(verification.file_size, 0);
}

#[tokio::test(start_paused = true)]
async fn diagnostic_timeout_uses_the_five_second_deadline() {
    let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = stalled.local_addr().unwrap();
    let servers = [format!("http://{address}"), format!("https://{address}/")];
    let checks = accelerated(check_servers(&servers, &[])).await;
    assert_eq!(checks.len(), servers.len());
    for (check, server) in checks.iter().zip(&servers) {
        assert_eq!(&check.url, server);
        assert_eq!(check.error.as_deref(), Some("Timeout (5s)"));
    }
    assert!(accelerated(head(&servers[0], "hash")).await.is_err());
}

#[tokio::test]
async fn a_refused_connection_is_reported_as_a_connection_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let servers = [format!("http://{}", listener.local_addr().unwrap())];
    drop(listener);
    let checks = check_servers(&servers, &[]).await;
    assert_eq!(checks[0].error.as_deref(), Some("Connection failed"));
    assert!(delete_authorized(&servers[0], "hash", TOKEN).await.is_err());
    assert!(download_from(&servers[0], "hash").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn interrupted_uploads_probe_before_attempting_another_put() {
    let server = Server::statuses(&[404, 503, 200]).await;
    accelerated(upload(&server.url, DATA, &file(), &signer().await))
        .await
        .unwrap();
    let requests = server.take();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, Method::HEAD);
    assert_eq!(requests[1].method, Method::PUT);
    assert_eq!(requests[2].method, Method::HEAD);
}

#[tokio::test(start_paused = true)]
async fn unverified_blobs_never_count_as_an_upload_even_after_four_puts() {
    let server = Server::statuses(&[200, 404, 200, 404, 200, 404, 200, 404]).await;
    let result = accelerated(upload_authorized(
        &server.url,
        DATA,
        &file(),
        TOKEN,
        true,
        drop,
    ))
    .await;
    assert_eq!(result.retries, 3);
    assert_eq!(result.error.as_deref(), Some("Verification failed"));
    assert_eq!(server.take().len(), 8);
}

#[tokio::test(start_paused = true)]
async fn verification_reports_the_http_error_when_the_last_head_probe_fails() {
    let server = Server::statuses(&[
        200, 500, 500, 500, 200, 500, 500, 500, 200, 500, 500, 500, 200, 500, 500, 503,
    ])
    .await;
    let result = accelerated(upload_authorized(
        &server.url,
        DATA,
        &file(),
        TOKEN,
        true,
        drop,
    ))
    .await;
    assert_eq!(result.retries, 3);
    assert_eq!(result.error.as_deref(), Some("HTTP 503"));
    assert_eq!(server.take().len(), 16);
}

#[tokio::test]
async fn unsafe_hashes_and_authorization_values_do_not_reach_the_server() {
    let server = Server::statuses(&[]).await;
    let bad_hash = "../other";
    assert!(head(&server.url, bad_hash).await.is_err());
    assert!(
        delete(&server.url, bad_hash, &signer().await)
            .await
            .is_err()
    );
    assert!(download_from(&server.url, bad_hash).await.is_err());
    assert!(
        delete_authorized(&server.url, "hash", "\nbad")
            .await
            .is_err()
    );
    assert!(server.take().is_empty());
}

#[tokio::test]
async fn corrupt_content_encoding_is_a_failed_download_and_falls_through_to_mirrors() {
    let bad_gzip = || {
        Reply::builder()
            .header("content-encoding", "gzip")
            .body(axum::body::Body::from("invalid compressed data"))
            .unwrap()
    };
    let server = Server::new([bad_gzip(), bad_gzip(), DATA.into_response()]).await;
    assert!(download_from(&server.url, &file().sha256).await.is_err());
    let servers = [server.url.clone(), format!("{}mirror", server.url)];
    assert_eq!(download(&servers, &file().sha256).await.unwrap(), DATA);
    assert_eq!(server.take().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn malformed_upload_headers_and_hashes_never_transmit_bytes() {
    let server = Server::statuses(&[]).await;
    let mut entry = file();
    for token in ["bad\nauth", TOKEN] {
        let result = upload_authorized(&server.url, DATA, &entry, token, true, drop).await;
        assert!(result.error.is_some());
        entry.sha256 = "../upload".into();
    }
    entry = file();
    entry.content_type = "bad\ncontent-type".into();
    let result = upload_authorized(&server.url, DATA, &entry, TOKEN, true, drop).await;
    assert!(result.error.is_some());
    assert!(server.take().is_empty());
}

#[tokio::test]
async fn refused_remote_signatures_leave_blossom_untouched() {
    // The single delete and batch delete each sign once. Upload signing gets three attempts.
    auth::with_rejecting_bunker(5, async |url| {
        let server = Server::statuses(&[]).await;
        let signer = auth::from_secret(&url).await.unwrap();
        let entry = file();
        let error = delete(&server.url, &entry.sha256, &signer)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "request rejected");
        let error = delete_auth(&signer, std::slice::from_ref(&entry.sha256), true)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "request rejected");
        let error = upload(&server.url, DATA, &entry, &signer)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "request rejected");
        assert!(server.take().is_empty());
    })
    .await;
}
