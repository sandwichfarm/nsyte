use super::*;

#[tokio::test]
async fn named_snapshot_preview_and_publication_agree_on_hash_and_descriptive_overrides() {
    let p = Project::new().await;
    p.configure(json!({"id": "docs"}));
    let source = p.seed_site(Some("docs"));
    let mut lines = [
        format!("{} /index.html\n", hash(PAGE)),
        format!("{} /assets/picture.bin\n", hash(ASSET)),
    ];
    lines.sort();
    let aggregate = hash(lines.concat());
    let args = [
        "snapshot",
        "--sec",
        SEC,
        "--title",
        "Release 2",
        "--no-description",
        "--created-at",
        "2023-11-14T22:13:21Z",
    ];
    let mut preview = args.to_vec();
    preview.extend(["--dry-run", "--dry-run-output", "preview"]);
    let dry_run = p.ok(&preview).await;
    contains(
        &dry_run,
        &[
            "Snapshot kind: 5128",
            "Snapshot created_at: 1700000001",
            "Snapshot title: Release 2",
            "Dry run only: snapshot was not signed or published.",
            &aggregate,
        ],
    );
    assert!(!dry_run.contains("Snapshot description:"));
    assert!(p.published().is_empty());
    let template = p.preview("preview/snapshot-5128.json");
    let output = p.ok(&args).await;
    let snapshot = p.last_event(5128);
    contains(
        &output,
        &[
            "Created snapshot for named site \"docs\"",
            "Published to 1 relay(s)",
            snapshot["id"].as_str().unwrap(),
            &aggregate,
        ],
    );
    assert_eq!(snapshot["tags"], template["tags"]);
    assert_eq!(snapshot["created_at"], CREATED + 1);
    assert_eq!(snapshot["content"], "");
    assert_eq!(
        tags(&snapshot, "a"),
        [json!(["a", format!("35128:{}:docs", pubkey())])]
    );
    assert_eq!(tags(&snapshot, "x"), [json!(["x", aggregate, "aggregate"])]);
    assert_eq!(tags(&snapshot, "client"), [json!(["client", "nsyte"])]);
    assert_eq!(tags(&snapshot, "title"), [json!(["title", "Release 2"])]);
    assert!(tags(&snapshot, "description").is_empty());
    assert!(tags(&snapshot, "d").is_empty());
    for name in ["path", "relay", "server"] {
        assert_eq!(tags(&snapshot, name), tags(&source, name));
    }
    assert!(p.server.state.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn snapshot_follows_manifest_hints_and_accepts_partial_relay_success() {
    let p = Project::new().await;
    let mirror = Relay::start().await;
    p.configure(json!({"id": "other"}));
    p.relay
        .seed(sign(15128, CREATED, json!([["relay", mirror.url]]), ""));
    let origin = format!("35128:{}:origin", pubkey());
    let aggregate = hash(b"existing aggregate");
    mirror.seed(sign(
        15128,
        CREATED + 1,
        json!([
            ["A", origin],
            ["path", "/index.html", hash(PAGE)],
            ["x", aggregate, "aggregate"],
            ["title", "Old title"],
            ["unrelated", "discard"]
        ]),
        "",
    ));
    p.relay.state.lock().unwrap().reject = Some("blocked: test relay is read-only".into());
    let args = [
        "snapshot",
        "--no-config",
        "-r",
        &p.relay.url,
        "--sec",
        SEC,
        "--no-title",
        "--description",
        "Frozen",
    ];
    let output = p.ok(&args).await;
    contains(
        &output,
        &[
            "Created snapshot for root site",
            "Snapshot description: Frozen",
            &format!("Published to 1 relay(s): {}", mirror.url),
        ],
    );
    assert!(p.published().is_empty());
    let event = mirror.state.lock().unwrap().published[0].clone();
    assert_eq!(
        tags(&event, "a"),
        [json!(["a", format!("15128:{}:", pubkey())])]
    );
    assert_eq!(tags(&event, "A"), [json!(["A", origin])]);
    assert_eq!(tags(&event, "x"), [json!(["x", aggregate, "aggregate"])]);
    assert!(tags(&event, "title").is_empty());
    assert!(tags(&event, "unrelated").is_empty());

    mirror.state.lock().unwrap().reject = Some("blocked: test relay is read-only".into());
    contains(
        &p.error(&args).await,
        &["Failed to publish snapshot event to any relay."],
    );
    assert_eq!(mirror.state.lock().unwrap().published.len(), 1);
}

#[tokio::test]
async fn snapshot_does_not_publish_an_ambiguous_or_incomplete_manifest() {
    let p = Project::new().await;
    for (i, (tags, message)) in [
        (json!([]), "Manifest must include at least one path tag"),
        (
            json!([["path", "/"]]),
            "Manifest contains an invalid path tag",
        ),
        (
            json!([["x", "", "aggregate"]]),
            "Manifest aggregate x tag is missing a hash value",
        ),
        (
            json!([
                ["x", hash(ASSET), "aggregate"],
                ["x", hash(PAGE), "aggregate"]
            ]),
            "Manifest contains multiple aggregate x tags",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        p.relay.seed(sign(15128, CREATED + i as u64, tags, ""));
        contains(&p.error(&["snapshot", "--sec", SEC]).await, &[message]);
    }
    assert!(p.published().is_empty());
}
