use super::*;
use crate::{FileEntry, manifest::site, relay::mock::MockRelay};
use serde_json::{Value, json};
use std::fs;

fn args(flags: &[&str]) -> Args {
    Args::parse_from(
        ["snapshot", "--no-config"]
            .into_iter()
            .chain(flags.iter().copied()),
    )
    .unwrap()
}

fn source(config: &Config, created_at: u64) -> Template {
    let file = FileEntry {
        path: "/index.html".into(),
        sha256: "a".repeat(64),
        ..Default::default()
    };
    site(&[file], config, created_at)
}

#[test]
fn cli_flags_can_inherit_replace_and_suppress_tags() {
    let inherited = args(&[]);
    let replacement = args(&["--title", "Release", "--description", "Details"]);
    let dropped = args(&["--no-title", "--no-description"]);
    for (name, value) in [("title", "Release"), ("description", "Details")] {
        assert_eq!(tag_override(&inherited, name), None);
        assert_eq!(tag_override(&replacement, name), Some(value));
        assert_eq!(tag_override(&dropped, name), Some(""));
    }
}

#[test]
fn fallback_relays_are_opt_in_and_explicit_relays_override_the_project() {
    let project = Config {
        relays: vec!["ws://localhost:9000/".into(), "ws://localhost:9000/".into()],
        ..Default::default()
    };
    assert_eq!(
        initial_relays(&args(&[]), &project).unwrap(),
        project.relays
    );
    for flag in ["--use-fallback-relays", "--use-fallbacks"] {
        let expected = crate::unique(
            project
                .relays
                .clone()
                .into_iter()
                .chain(crate::broadcast_relays()),
        );
        assert_eq!(initial_relays(&args(&[flag]), &project).unwrap(), expected);
    }
    let cli = args(&["-r", "ws://localhost:9001, ws://localhost:9001/"]);
    assert_eq!(
        initial_relays(&cli, &project).unwrap(),
        ["ws://localhost:9001/"]
    );
    assert!(initial_relays(&cli.with("relays", "ws://["), &project).is_err());
    assert!(initial_relays(&cli.with("relays", ""), &project).is_err());
}

#[test]
fn summary_shows_source_hash_timestamp_and_present_tags_in_order() {
    let source = Event {
        kind: 15128,
        id: "manifest-id".into(),
        created_at: 1,
        tags: vec![vec!["x".into(), "given".into(), "aggregate".into()]],
        ..Default::default()
    };
    let expected = format!(
        "Source manifest: {}\nAggregate hash: given\nSnapshot kind: 5128\nSnapshot created_at: 1 ({})",
        ui::manifest_age("manifest-id", 1),
        ui::timestamp(1)
    );
    let bare = snapshot(&source, None, None, 1).unwrap();
    assert_eq!(ui::strip_ansi(&summary(&source, &bare)), expected);
    let rich = snapshot(&source, Some("Title"), Some("Notes"), 1).unwrap();
    assert_eq!(
        ui::strip_ansi(&summary(&source, &rich)),
        format!("{expected}\nSnapshot title: Title\nSnapshot description: Notes")
    );
    let escaped = snapshot(&source, Some("A\x1b[2J"), None, 1).unwrap();
    assert_eq!(
        ui::strip_ansi(&summary(&source, &escaped)),
        format!("{expected}\nSnapshot title: A�[2J")
    );
    assert_eq!(escaped.tags[1][1], "A\x1b[2J");
}

#[tokio::test]
async fn named_dry_run_fetches_only_the_authors_site_and_writes_an_unsigned_template() {
    let key = nostr::SecretKey::generate().to_secret_hex();
    let signer = auth::from_secret(&key).await.unwrap();
    let named = Config {
        id: Some("blog".into()),
        title: Some("Original".into()),
        description: Some("Inherited".into()),
        ..Default::default()
    };
    let event = signer.sign(&source(&named, 10)).await.unwrap();
    let root = signer.sign(&source(&Config::default(), 11)).await.unwrap();
    let relay = MockRelay::start(vec![root, event.clone()]).await;
    let dir = tempfile::tempdir().unwrap();
    let args = args(&[
        "--sec",
        &key,
        "-r",
        &relay.url(),
        "-d",
        "blog",
        "--dry-run",
        "--dry-run-output",
        dir.path().to_str().unwrap(),
        "--dry-run-show-kinds",
        "5128",
        "--created-at",
        "1700000000",
        "--title",
        "release",
        "--no-description",
    ]);
    run(&args).await.unwrap();
    assert!(relay.published().is_empty());
    assert!(relay.frames().iter().any(|frame| {
        frame[0] == "REQ"
            && frame[2]["authors"] == json!([event.pubkey])
            && frame[2]["kinds"] == json!([35128])
            && frame[2]["#d"] == json!(["blog"])
    }));
    let preview = fs::read(dir.path().join("snapshot-5128.json")).unwrap();
    let expected = snapshot(&event, Some("release"), Some(""), 1700000000).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&preview).unwrap(),
        json!(expected)
    );
    let blocked = dir.path().join("not-a-directory");
    fs::write(&blocked, "untouched").unwrap();
    let bad_output = args.with("dry-run-output", blocked.to_str().unwrap());
    assert!(run(&bad_output).await.is_err());
    assert_eq!(fs::read_to_string(blocked).unwrap(), "untouched");
    assert!(relay.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn live_snapshot_follows_hints_and_publishes_to_all_trusted_relays() {
    let key = nostr::SecretKey::generate().to_secret_hex();
    let signer = auth::from_secret(&key).await.unwrap();
    let mut config = Config {
        title: Some("Fresh".into()),
        description: Some("Current".into()),
        ..Default::default()
    };
    let current = signer.sign(&source(&config, 20)).await.unwrap();
    let hinted = MockRelay::start(vec![current.clone()]).await;
    config.relays = hinted.relays();
    config.title = Some("Older".into());
    let older = signer.sign(&source(&config, 10)).await.unwrap();
    let primary = MockRelay::start(vec![older]).await;
    primary.reject("rejected by primary");
    let args = args(&[
        "--sec",
        &key,
        "--relays",
        &primary.url(),
        "--created-at",
        "1700000000",
        "--no-title",
        "--description",
        "release",
    ]);
    run(&args).await.unwrap();
    let published = hinted.published();
    assert_eq!(published.len(), 1);
    assert_eq!(primary.published(), published);
    assert!(relay::verify(&published[0]));
    assert_eq!(published[0].pubkey, current.pubkey);
    assert_eq!(
        published[0].template(),
        snapshot(&current, Some(""), Some("release"), 1700000000).unwrap()
    );
    relay::close().await;
}

#[tokio::test]
async fn config_supplies_site_and_relays_and_total_rejection_is_an_error() {
    let key = nostr::SecretKey::generate().to_secret_hex();
    let signer = auth::from_secret(&key).await.unwrap();
    let mut config = Config {
        id: Some("blog".into()),
        servers: vec!["https://example.com".into()],
        ..Default::default()
    };
    let event = signer.sign(&source(&config, 20)).await.unwrap();
    let relay = MockRelay::start(vec![event]).await;
    relay.reject("rejected");
    config.relays = relay.relays();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let args = Args::parse_from([
        "snapshot",
        "--sec",
        &key,
        "--config",
        path.to_str().unwrap(),
    ])
    .unwrap();
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "Failed to publish snapshot event to any relay."
    );
    assert_eq!(relay.published().len(), 1);
    let root = args.with("name", "");
    assert_eq!(
        run(&root).await.unwrap_err().to_string(),
        "No manifest found for root site."
    );
    assert_eq!(relay.published().len(), 1);
    relay::close().await;
}

#[tokio::test]
async fn command_stops_before_publishing_when_input_or_source_is_invalid() {
    let key = nostr::SecretKey::generate().to_secret_hex();
    let relay = MockRelay::start(vec![]).await;
    let invalid = args(&["--sec", "invalid", "--relays", &relay.url()]);
    assert!(run(&invalid).await.is_err());
    let unconfigured = args(&["--sec", &key]);
    assert_eq!(
        run(&unconfigured).await.unwrap_err().to_string(),
        "No relays configured and fallbacks disabled."
    );
    assert!(relay.frames().is_empty());

    let named = args(&["--sec", &key, "--relays", &relay.url(), "--name", "absent"]);
    assert_eq!(
        run(&named).await.unwrap_err().to_string(),
        "No manifest found for named site \"absent\"."
    );
    let signer = auth::from_secret(&key).await.unwrap();
    let malformed = site(&[], &Config::default(), 30);
    relay.replace(vec![signer.sign(&malformed).await.unwrap()]);
    let root = args(&["--sec", &key, "--relays", &relay.url()]);
    assert_eq!(
        run(&root).await.unwrap_err().to_string(),
        "Manifest must include at least one path tag"
    );
    assert!(relay.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn unreadable_config_stops_before_signing() {
    let key = nostr::SecretKey::generate().to_secret_hex();
    let dir = tempfile::tempdir().unwrap();
    let bad_config = Args::parse_from([
        "snapshot",
        "--config",
        dir.path().to_str().unwrap(),
        "--sec",
        &key,
    ])
    .unwrap();
    let error = run(&bad_config).await.unwrap_err();
    assert!(error.to_string().contains("Failed to read project file"));
}

#[test]
fn transport_diagnostics_are_distinct_from_empty_results() {
    let discovery = Err(anyhow::anyhow!("Discovery unavailable"));
    let error = snapshot_source(discovery, "root site").unwrap_err();
    assert_eq!(error.to_string(), "Discovery unavailable");
    let publish = Err(anyhow::anyhow!("Relay transport unavailable"));
    let error = accepted_relays(publish).unwrap_err();
    assert_eq!(error.to_string(), "Relay transport unavailable");
}

#[tokio::test]
async fn remote_signing_denial_prevents_publication() {
    let relay = MockRelay::start(vec![]).await;
    let source = Event {
        kind: 15128,
        pubkey: "a".repeat(64),
        tags: source(&Config::default(), 1).tags,
        ..Default::default()
    };
    let template = snapshot(&source, None, None, 2).unwrap();
    auth::with_rejecting_bunker(1, async |link| {
        let signer = auth::from_secret(&link).await.unwrap();
        let error = publish(&signer, &template, &relay.relays(), "root site")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "request rejected");
        assert!(relay.frames().is_empty());
    })
    .await;
}
