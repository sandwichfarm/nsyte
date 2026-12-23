use super::*;
use nostr::{Keys, ToBech32};

#[tokio::test]
async fn deploy_matches_preview_and_publishes_all_requested_metadata() {
    let p = Project::new().await;
    p.configure(json!({
        "fallback": "index.html",
        "source": "https://git.example.test/notes",
        "profile": {"name": "Field reporter", "about": "Notes from the test bench"},
        "appHandler": {"id": "reader", "kinds": [1], "name": "Reader"},
        "publishAppHandler": true,
        "publishProfile": true,
        "publishRelayList": true,
        "publishServerList": true
    }));
    p.write("dist/index.html", PAGE);
    p.write("dist/assets/picture.bin", ASSET);
    p.write(".nsyte-ignore", "dist/*.private\r\n");
    p.write("dist/draft.private", "not for publication");
    let preview = p
        .ok(&[
            "deploy",
            "dist",
            "-i",
            "--sec",
            SEC,
            "--dry-run",
            "--dry-run-output",
            "preview",
        ])
        .await;
    contains(
        &preview,
        &["[DRY RUN]", "Total local files: 2", "manifest-15128.json"],
    );
    assert!(p.published().is_empty());
    assert!(p.server.state.lock().unwrap().requests.is_empty());

    let output = p
        .ok(&[
            "deploy",
            "dist",
            "-i",
            "--sec",
            SEC,
            "--created-at",
            "1700000000",
        ])
        .await;
    contains(
        &output,
        &[
            "Site manifest event successfully published to relays",
            "Site: root site",
            "nsite.test",
            "nsyte run npub1",
        ],
    );
    assert_eq!(p.published().len(), 5);
    for (kind, file) in [
        (15128, "manifest"),
        (31990, "app-handler"),
        (0, "profile"),
        (10002, "relay-list"),
        (10063, "server-list"),
    ] {
        let preview = p.preview(&format!("preview/{file}-{kind}.json"));
        let event = p.last_event(kind);
        assert_eq!(event["created_at"], CREATED);
        assert_eq!(event["pubkey"], pubkey());
        assert_eq!(event["kind"], preview["kind"]);
        assert_eq!(event["content"], preview["content"]);
        // Upload completion order is allowed to differ from scan order.
        let sorted = |value: &Value| {
            let mut tags = value["tags"].as_array().unwrap().clone();
            tags.sort_by_key(Value::to_string);
            tags
        };
        assert_eq!(sorted(&event), sorted(&preview));
    }
    let manifest = p.last_event(15128);
    assert!(tags(&manifest, "d").is_empty());
    let paths = tags(&manifest, "path");
    assert_eq!(paths.len(), 3);
    for (path, data) in [
        ("/index.html", PAGE),
        ("/404.html", PAGE),
        ("/assets/picture.bin", ASSET),
    ] {
        assert!(paths.contains(&json!(["path", path, hash(data)])));
        assert_eq!(p.server.state.lock().unwrap().blobs[&hash(data)], data);
    }
    assert_eq!(p.server.calls(Method::PUT).len(), 2);
    assert_eq!(p.server.calls(Method::HEAD).len(), 4);
    assert_eq!(
        tags(&p.last_event(10002), "r"),
        [json!(["r", p.relay.url, "write"])]
    );
    assert_eq!(
        tags(&p.last_event(10063), "server"),
        [json!(["server", p.server.url])]
    );

    let npub = Keys::parse(SEC).unwrap().public_key().to_bech32().unwrap();
    let report = p.ok(&["debug", &npub, "--verbose", "--show-events"]).await;
    contains(
        &report,
        &[
            "NSITE DEBUG REPORT",
            "Profile found",
            "EVENT DETAILS",
            "All checks passed!",
            "Debug complete.",
            "Field reporter",
            manifest["id"].as_str().unwrap(),
        ],
    );
}

#[tokio::test]
async fn named_deploy_compares_correct_manifest_syncs_missing_blobs_and_forces_reupload() {
    let p = Project::new().await;
    p.seed_site(None);
    p.write("dist/index.html", PAGE);
    let output = p
        .ok(&["dpl", "dist", "-i", "--name", "docs", "--sec", SEC])
        .await;
    contains(&output, &["Site: docs (named site)", "nsyte run naddr1"]);
    assert_eq!(tags(&p.last_event(35128), "d"), [json!(["d", "docs"])]);
    // The existing root blob can be shared, but it does not count as a named-site match.
    assert_eq!(p.server.calls(Method::HEAD), [hash(PAGE)]);
    assert!(p.server.calls(Method::PUT).is_empty());

    let args = ["deploy", "dist", "-i", "-d", "docs", "--sec", SEC];
    let repeated = p.error(&args).await;
    contains(&repeated, &["No new files to upload.", "--sync", "--force"]);
    assert_eq!(p.published().len(), 1);
    p.server.state.lock().unwrap().blobs.clear();
    let mut sync = args.to_vec();
    sync.push("--sync");
    p.ok(&sync).await;
    assert_eq!(p.server.calls(Method::PUT), [hash(PAGE)]);
    assert_eq!(p.server.calls(Method::HEAD).len(), 3);
    let mut force = args.to_vec();
    force.push("--force");
    p.ok(&force).await;
    assert_eq!(p.server.calls(Method::PUT), [hash(PAGE), hash(PAGE)]);
    // Force bypasses the preflight HEAD but still verifies after upload.
    assert_eq!(p.server.calls(Method::HEAD).len(), 4);
}

#[tokio::test]
async fn deployment_is_blocked_before_upload_when_scan_finds_a_test_secret() {
    let p = Project::new().await;
    p.write(
        "dist/config.js",
        format!("const NOSTR_KEY = \"nsec1{}e5ycp\";", "q".repeat(58)),
    );
    let blocked = p.error(&["deploy", "dist", "-i", "--sec", SEC]).await;
    contains(&blocked, &["Deploy stopped:", "--skip-secrets-scan"]);
    assert!(p.published().is_empty());
    assert!(p.server.state.lock().unwrap().requests.is_empty());

    p.ok(&["deploy", "dist", "-i", "--sec", SEC, "--skip-secrets-scan"])
        .await;
    assert_eq!(p.published().len(), 1);
    assert_eq!(p.server.calls(Method::PUT).len(), 1);
}

#[tokio::test]
async fn deployment_distinguishes_storage_failure_from_relay_rejection() {
    let p = Project::new().await;
    p.write("dist/index.html", PAGE);
    p.server.state.lock().unwrap().forbidden.insert(hash(PAGE));
    let args = ["deploy", "dist", "-i", "-f", "--sec", SEC];
    let storage_failure = p.error(&args).await;
    contains(
        &storage_failure,
        &["Deploy failed: no files were uploaded successfully."],
    );
    assert!(p.server.state.lock().unwrap().blobs.is_empty());

    p.server.state.lock().unwrap().forbidden.clear();
    p.relay.state.lock().unwrap().reject = Some("blocked: test relay is read-only".into());
    let relay_failure = p.error(&args).await;
    contains(
        &relay_failure,
        &["Deploy failed: manifest was not accepted by any relay."],
    );
    assert_eq!(p.server.state.lock().unwrap().blobs[&hash(PAGE)], PAGE);
}

#[tokio::test]
async fn deployment_uses_outboxes_for_publication_but_keeps_configured_hints() {
    let p = Project::new().await;
    let outbox = Relay::start().await;
    let inbox = Relay::start().await;
    let other_server = Blossom::start().await;
    p.relay.seed(sign(
        10002,
        CREATED,
        json!([["r", outbox.url, "write"], ["r", inbox.url, "read"]]),
        "",
    ));
    p.relay.seed(sign(
        10063,
        CREATED,
        json!([["server", other_server.url]]),
        "",
    ));
    p.relay.state.lock().unwrap().reject = Some("blocked: read-only".into());
    p.write("dist/index.html", PAGE);
    p.ok(&["deploy", "dist", "--sec", SEC, "-i", "--verbose"])
        .await;
    assert!(p.published().is_empty());
    assert!(inbox.state.lock().unwrap().published.is_empty());
    assert!(other_server.state.lock().unwrap().requests.is_empty());
    let publications = &outbox.state.lock().unwrap().published;
    assert_eq!(publications.len(), 1);
    assert_eq!(
        tags(&publications[0], "relay"),
        [json!(["relay", p.relay.url])]
    );
    assert_eq!(
        tags(&publications[0], "server"),
        [json!(["server", p.server.url])]
    );
}

#[tokio::test]
async fn announce_publishes_a_handler_and_one_recommendation_per_kind() {
    let p = Project::new().await;
    p.configure(json!({
        "id": "reader",
        "appHandler": {
            "kinds": [1, 30023], "name": "Field reader", "description": "Open a note",
            "platforms": {"web": {"patterns": [
                {"url": "https://reader.test/<bech32>", "entities": ["note", "naddr"]}
            ]}}
        }
    }));
    let output = p
        .ok(&["annc", "--all", "--sec", SEC, "--created-at", "1700000000"])
        .await;
    contains(
        &output,
        &["Announcement Summary:", "Successfully published 2/2 items"],
    );
    let handler = p.last_event(31990);
    assert_eq!(tags(&handler, "d"), [json!(["d", "reader"])]);
    assert_eq!(
        tags(&handler, "k"),
        [json!(["k", "1"]), json!(["k", "30023"])]
    );
    assert_eq!(tags(&handler, "web").len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(handler["content"].as_str().unwrap()).unwrap(),
        json!({"name":"Field reader","about":"Open a note"})
    );
    let mut kinds = Vec::new();
    for event in p.published().iter().filter(|e| e["kind"] == 31989) {
        assert_eq!(event["created_at"], CREATED);
        assert_eq!(
            tags(event, "a"),
            [json!(["a", format!("31990:{}:reader", pubkey()), ""])]
        );
        kinds.extend(tags(event, "d"));
    }
    kinds.sort_by_key(Value::to_string);
    assert_eq!(kinds, [json!(["d", "1"]), json!(["d", "30023"])]);
    assert!(p.server.state.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn multi_server_deploy_shares_signed_batches_and_reports_partial_storage_success() {
    let p = Project::new().await;
    let mirror = Blossom::start().await;
    p.configure(json!({"id":"other"}));
    p.write("dist/index.html", PAGE);
    for index in 0..20 {
        p.write(&format!("dist/{index:02}.txt"), format!("note {index}"));
    }
    let missing = hash("note 1");
    p.server
        .state
        .lock()
        .unwrap()
        .forbidden
        .insert(missing.clone());
    mirror.state.lock().unwrap().forbidden.insert(missing);
    let servers = format!("{},{}", p.server.url, mirror.url);
    let result = p
        .ok(&[
            "upload",
            "dist",
            "--no-config",
            "--non-interactive",
            "--sec",
            SEC,
            "-r",
            &p.relay.url,
            "-s",
            &servers,
            "--concurrency",
            "3",
            "--use-fallbacks",
        ])
        .await;
    contains(
        &result,
        &[
            "deprecated",
            "Site: root site",
            "Site manifest event successfully published",
        ],
    );
    let manifest = p.last_event(15128);
    assert_eq!(tags(&manifest, "path").len(), 21);
    assert_eq!(tags(&manifest, "server").len(), 2);
    assert!(tags(&manifest, "title").is_empty());
    let batches = |server: &Blossom| {
        let state = server.state.lock().unwrap();
        assert_eq!(state.blobs.len(), 20);
        assert_eq!(state.auth.len(), 21);
        let mut tokens = std::collections::BTreeMap::new();
        for token in &state.auth {
            tokens.insert(tags(token, "x").len(), token["id"].clone());
            assert_eq!(token["content"], "Upload blobs via nsyte");
        }
        assert_eq!(tokens.keys().copied().collect::<Vec<_>>(), [1, 20]);
        tokens
    };
    assert_eq!(batches(&p.server), batches(&mirror));
}
