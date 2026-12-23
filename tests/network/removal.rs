use super::*;

fn assert_deletion(event: &Value, source: &Value, name: &str) {
    let kind = source["kind"].as_u64().unwrap();
    assert_eq!(event["kind"], 5);
    assert_eq!(tags(event, "e")[0][1], source["id"]);
    assert_eq!(
        tags(event, "a")[0][1],
        format!("{kind}:{}:{name}", pubkey())
    );
    assert_eq!(tags(event, "k")[0][1], kind.to_string());
    assert_eq!(tags(event, "client"), [json!(["client", "nsyte"])]);
}

#[tokio::test]
async fn removal_previews_and_unanswered_prompts_leave_the_site_untouched() {
    let p = Project::new().await;
    let original = p.seed_site(Some("docs"));
    for (command, file, cancelled) in [
        ("delete", "delete-5.json", "Delete cancelled."),
        ("undeploy", "undeploy-delete-5.json", "Undeploy cancelled."),
    ] {
        let mut args = vec![command, "-d", "docs", "--sec", SEC];
        if command == "delete" {
            args.push("--include-blobs");
        }
        let prompt = p.ok(&args).await;
        contains(&prompt, &[cancelled]);
        args.extend([
            "--dry-run",
            "--dry-run-output",
            "preview",
            "--created-at",
            "1700000001",
        ]);
        let preview = p.ok(&args).await;
        contains(
            &preview,
            &[
                "2 blob(s) would be deleted from 1 server(s).",
                "Dry run only: delete event was not signed or published.",
            ],
        );
        let event = p.preview(&format!("preview/{file}"));
        assert_deletion(&event, &original, "docs");
        assert_eq!(event["created_at"], CREATED + 1);
    }
    assert!(p.published().is_empty());
    assert!(p.server.state.lock().unwrap().requests.is_empty());
    assert_eq!(p.server.state.lock().unwrap().blobs.len(), 2);
}

#[tokio::test]
async fn delete_defaults_to_the_root_even_in_a_named_project_and_preserves_blobs() {
    let p = Project::new().await;
    p.configure(json!({"id":"docs"}));
    let root = p.seed_site(None);
    p.seed_site(Some("docs"));
    let output = p.ok(&["purge", "-y", "--sec", SEC]).await;
    contains(
        &output,
        &["deprecated", "Successfully deleted root site from relays"],
    );
    let deletion = p.last_event(5);
    assert_deletion(&deletion, &root, "");
    assert_eq!(deletion["pubkey"], pubkey());
    assert!(p.server.calls(Method::DELETE).is_empty());
    assert_eq!(p.server.state.lock().unwrap().blobs.len(), 2);
}

#[tokio::test]
async fn deleting_blobs_deduplicates_paths_and_reuses_batched_authorization_across_servers() {
    let p = Project::new().await;
    let mirror = Blossom::start().await;
    let mut paths = vec![json!(["d", "docs"])];
    for n in 0..21 {
        let data = format!("page {n}");
        let id = p.server.seed(data.as_bytes());
        mirror.seed(data.as_bytes());
        paths.push(json!(["path", format!("/{n}.html"), id]));
    }
    paths.push(json!(["path", "/404.html", hash("page 0")]));
    let source = sign(35128, CREATED, json!(paths), "");
    p.relay.seed(source.clone());
    let servers = format!("{}, {}/", p.server.url, mirror.url);
    let output = p
        .ok(&[
            "delete",
            "-y",
            "-d",
            "docs",
            "--sec",
            SEC,
            "--include-blobs",
            "-s",
            &servers,
        ])
        .await;
    contains(
        &output,
        &[
            "Successfully deleted named site \"docs\"",
            "... and 17 more files",
            "Found 21 unique blobs to delete",
            "42 blobs deleted",
        ],
    );
    assert!(
        output.find("Publishing delete event").unwrap() < output.find("Deleting blobs").unwrap()
    );
    assert_deletion(&p.last_event(5), &source, "docs");
    for server in [&p.server, &mirror] {
        assert_eq!(server.calls(Method::DELETE).len(), 21);
        let store = server.state.lock().unwrap();
        assert!(store.blobs.is_empty());
        assert_eq!(store.auth.len(), 21);
        assert!(store.auth[..20].iter().all(|token| token == &store.auth[0]));
        assert_eq!(tags(&store.auth[0], "x").len(), 20);
        assert_eq!(tags(&store.auth[20], "x").len(), 1);
        assert_eq!(store.auth[0]["content"], "Delete blobs via nsyte");
    }
    assert_eq!(
        p.server.state.lock().unwrap().auth,
        mirror.state.lock().unwrap().auth
    );
}

#[tokio::test]
async fn undeploy_attempts_blob_deletion_before_publishing_even_with_missing_or_denied_blobs() {
    let p = Project::new().await;
    let source = p.seed_site(Some("docs"));
    let missing = Blossom::start().await;
    p.server.state.lock().unwrap().forbidden.insert(hash(PAGE));
    let servers = format!("{},{}", p.server.url, missing.url);
    let output = p
        .ok(&[
            "undeploy",
            "-y",
            "-d",
            "docs",
            "--sec",
            SEC,
            "--servers",
            &servers,
        ])
        .await;
    contains(
        &output,
        &[
            "This will delete 2 blobs from 2 servers",
            "403: blocked by fixture",
            "Not found",
            "1 blobs deleted",
            "1 deletions failed",
            "Successfully removed named site \"docs\" from relays",
        ],
    );
    assert!(
        output.find("Blob deletion summary").unwrap()
            < output.find("Publishing delete event").unwrap()
    );
    assert_deletion(&p.last_event(5), &source, "docs");
    assert_eq!(missing.calls(Method::DELETE).len(), 2);
    let store = p.server.state.lock().unwrap();
    assert_eq!(store.blobs.len(), 1);
    assert!(store.blobs.contains_key(&hash(PAGE)));
    assert_eq!(store.auth[0]["content"], "Delete blobs via nsyte undeploy");
}

#[tokio::test]
async fn rejected_deletions_return_failure_and_undeploy_reports_removed_blobs() {
    let p = Project::new().await;
    p.seed_site(None);
    p.relay.state.lock().unwrap().reject = Some("blocked: test relay is read-only".into());
    let message = "Failed to publish delete event to some or all relays";
    contains(&p.error(&["delete", "-y", "--sec", SEC]).await, &[message]);
    assert!(p.server.calls(Method::DELETE).is_empty());
    contains(
        &p.error(&["undeploy", "-y", "--sec", SEC]).await,
        &[message, "2 blobs deleted"],
    );
    assert!(p.server.state.lock().unwrap().blobs.is_empty());
    assert!(p.published().is_empty());
}

#[tokio::test]
async fn undeploy_publishes_manifest_deletion_when_there_are_no_blobs_or_servers() {
    let p = Project::new().await;
    let root = sign(15128, CREATED, json!([["title", "Empty site"]]), "");
    p.relay.seed(root.clone());
    let empty = p.ok(&["undeploy", "-y", "--sec", SEC]).await;
    contains(
        &empty,
        &[
            "No blob hashes found in manifest.",
            "Successfully removed root site",
        ],
    );
    assert_deletion(&p.last_event(5), &root, "");
    let named = p.seed_site(Some("docs"));
    p.configure(json!({"servers":[]}));
    let no_servers = p.ok(&["undeploy", "-y", "-d", "docs", "--sec", SEC]).await;
    contains(
        &no_servers,
        &["No blossom servers configured. Skipping blob deletion."],
    );
    assert_deletion(&p.last_event(5), &named, "docs");
    assert!(p.server.calls(Method::DELETE).is_empty());
}

#[tokio::test]
async fn deleting_a_live_site_removes_all_revisions_but_preserves_named_sites_and_snapshots() {
    // All state in this workflow is written by the CLI itself.
    let p = Project::new().await;
    p.write("dist/index.html", PAGE);
    p.ok(&[
        "deploy",
        "dist",
        "-i",
        "--sec",
        SEC,
        "--created-at",
        "1700000000",
    ])
    .await;
    p.ok(&[
        "deploy",
        "dist",
        "-i",
        "-d",
        "docs",
        "--sec",
        SEC,
        "--created-at",
        "1700000000",
    ])
    .await;
    let updated = b"<h1>Updated</h1>";
    p.write("index.html", updated);
    p.ok(&[
        "put",
        "index.html",
        "/",
        "--sec",
        SEC,
        "--created-at",
        "1700000001",
    ])
    .await;
    p.ok(&["snapshot", "--sec", SEC, "--created-at", "1700000002"])
        .await;
    let snapshot = p.last_event(5128);
    assert_eq!(
        tags(&snapshot, "path"),
        [json!(["path", "/index.html", hash(updated)])]
    );
    let owner = pubkey();
    contains(
        &p.ok(&["status", "-p", &owner]).await,
        &["Manifest versions found: 2"],
    );
    let get = ["get", "/index.html", "-p", &owner];
    assert_eq!(p.run(&get, 0).await.stdout, updated);

    p.ok(&["delete", "-y", "--sec", SEC]).await;
    contains(&p.error(&get).await, &["No manifest found for root site."]);
    contains(
        &p.ok(&["sites", "-p", &owner]).await,
        &["Found 1 site(s):", "NAMED:docs"],
    );
    let mut named = get.to_vec();
    named.extend(["--name", "docs"]);
    assert_eq!(p.run(&named, 0).await.stdout, PAGE);
    p.ok(&["undeploy", "-y", "--sec", SEC, "-d", "docs"]).await;
    contains(
        &p.ok(&["sites", "-p", &owner]).await,
        &["No sites found for this pubkey."],
    );
    assert!(
        p.relay
            .state
            .lock()
            .unwrap()
            .events
            .iter()
            .any(|event| json!(event) == snapshot)
    );
    let store = p.server.state.lock().unwrap();
    assert!(!store.blobs.contains_key(&hash(PAGE)));
    assert_eq!(store.blobs[&hash(updated)], updated);
}
