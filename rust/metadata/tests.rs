use std::{fs, path::Path};

use serde_json::{Value, json};

use super::*;
use crate::relay::mock::MockRelay;

fn args() -> Args {
    Args::default().with("created-at", "1700000000")
}

fn config() -> Config {
    Config {
        relays: vec!["wss://outbox.example".into()],
        servers: vec!["https://blossom.example".into()],
        publish_app_handler: true,
        publish_profile: true,
        publish_relay_list: true,
        publish_server_list: true,
        app_handler: Some(json!({"id":"reader", "kinds":[1, 30023]})),
        profile: Some(json!({"name":"Alice", "about":"Reader"})),
        ..Default::default()
    }
}

fn secret() -> String {
    nostr::SecretKey::generate().to_secret_hex()
}

fn announce_args(path: &Path) -> Args {
    Args::parse_from(["announce", "--config", path.to_str().unwrap()])
        .unwrap()
        .with("created-at", "1700000000")
}

fn assert_failure(result: Result<()>) {
    assert_eq!(result.unwrap_err().downcast::<Exit>().unwrap().0, 1);
}

#[test]
fn deploy_order_timestamps_and_explicit_tags() {
    let events = templates(&args(), &config(), "").unwrap();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [31990, 0, 10002, 10063]
    );
    assert!(events.iter().all(|e| e.created_at == 1700000000));
    assert_eq!(
        events[0].tags,
        [
            ["d", "reader"],
            ["client", "nsyte"],
            ["k", "1"],
            ["k", "30023"]
        ]
    );
    assert!(events[0].content.is_empty());
    assert_eq!(events[1].content, r#"{"name":"Alice","about":"Reader"}"#);
    assert!(events[1].tags.is_empty());
    assert_eq!(events[2].tags, [["r", "wss://outbox.example", "write"]]);
    assert_eq!(events[3].tags, [["server", "https://blossom.example"]]);
    assert!(events[2..].iter().all(|e| e.content.is_empty()));
}

#[test]
fn handler_patterns_native_platforms_and_nip01_mapping() {
    let config = Config {
        id: Some("site".into()),
        app_handler: Some(json!({
            "id": "explicit_id", "kinds": [0, 65535],
            "name": "Viewer 📖", "description": "Notes", "icon": "https://site.example/icon",
            "platforms": {
                "linux":"viewer.desktop", "android":"app.viewer", "ios":"viewer:",
                "windows":"app.exe", "macos":"mac.viewer",
                "web":{"patterns":[
                    {"url":"https://site.example/<bech32>", "entities":["nevent","note"]},
                    {"url":"https://site.example/view/<bech32>"},
                    {"url":"https://site.example/all", "entities":[]},
                    {"entities":["npub"]}
                ]}
            }
        })),
        ..Default::default()
    };
    let event = Item::Handler
        .events(&args(), &config, "", Mode::Publish)
        .unwrap()
        .remove(0);
    assert_eq!(
        event.content,
        r#"{"name":"Viewer 📖","about":"Notes","picture":"https://site.example/icon"}"#
    );
    assert_eq!(
        json!(event.tags),
        json!([
            ["d", "explicit_id"],
            ["client", "nsyte"],
            ["k", "0"],
            ["k", "65535"],
            ["web", "https://site.example/<bech32>", "nevent"],
            ["web", "https://site.example/<bech32>", "note"],
            ["web", "https://site.example/view/<bech32>"],
            ["web", "https://site.example/all"],
            ["android", "app.viewer"],
            ["ios", "viewer:"],
            ["macos", "mac.viewer"],
            ["windows", "app.exe"],
            ["linux", "viewer.desktop"]
        ])
    );
    assert_eq!(
        templates(&args().with("publish-app-handler", "true"), &config, "").unwrap(),
        [event]
    );
}

#[test]
fn no_automatic_web_tags_and_named_site_fallback() {
    let config = Config {
        id: Some("my-site".into()),
        gateway_hostnames: vec!["gateway.example".into()],
        app_handler: Some(json!({
            "kinds": [7], "name":"", "description":"Desc", "icon":"",
            "platforms":{"web":{"url":"https://legacy.example"},"android":""}
        })),
        ..Default::default()
    };
    let flags = args().with("publish-app-handler", "true");
    let event = templates(&flags, &config, "").unwrap().remove(0);
    assert_eq!(
        event.tags,
        [["d", "my-site"], ["client", "nsyte"], ["k", "7"]]
    );
    assert_eq!(event.content, r#"{"about":"Desc"}"#);
    let no_app = Config {
        app_handler: None,
        ..config
    };
    let flags = flags.with("handler-kinds", " 1, xyz, 0x10,0,30023 ");
    let event = templates(&flags, &no_app, "").unwrap().remove(0);
    assert_eq!(
        event.tags,
        [
            ["d", "my-site"],
            ["client", "nsyte"],
            ["k", "1"],
            ["k", "16"],
            ["k", "0"],
            ["k", "30023"]
        ]
    );
}

#[test]
fn recommendations_use_author_and_one_event_per_kind() {
    let pubkey = "aa".repeat(32);
    let drafts = Item::Recommendation
        .events(&args(), &config(), &pubkey, Mode::Publish)
        .unwrap();
    assert_eq!(drafts.len(), 2);
    for (event, kind) in drafts.iter().zip(["1", "30023"]) {
        assert_eq!(event.kind, 31989);
        assert!(event.content.is_empty());
        assert_eq!(event.created_at, 1700000000);
        assert_eq!(
            json!(&event.tags),
            json!([
                ["d", kind],
                ["a", format!("31990:{pubkey}:reader"), ""],
                ["client", "nsyte"]
            ])
        );
    }
}

#[test]
fn cli_enables_metadata_and_previews_override_destinations() {
    let config = Config {
        publish_app_handler: false,
        publish_profile: false,
        publish_relay_list: false,
        publish_server_list: false,
        ..config()
    };
    assert!(templates(&args(), &config, "").unwrap().is_empty());
    let args = Args::parse_from([
        "deploy",
        ".",
        "--publish-profile",
        "--publish-relay-list",
        "--publish-server-list",
        "--publish-app-handler",
        "--handler-kinds",
        "xyz, 2",
        "--relays",
        "wss://other.example",
        "--servers",
        " https://other.example/a, ,https://another.example/ ",
    ])
    .unwrap();
    let drafts = templates(&args, &config, "").unwrap();
    assert_eq!(drafts.len(), 4);
    assert_eq!(drafts[0].tags[2], ["k", "2"]);
    assert_eq!(drafts[2].tags, [["r", "wss://other.example/", "write"]]);
    assert_eq!(
        drafts[3].tags,
        [
            ["server", "https://other.example/a"],
            ["server", "https://another.example/"]
        ]
    );
    let other = args.with("servers", "  , ").with("handler-kinds", "bad");
    assert_eq!(templates(&other, &config, "").unwrap().len(), 2);
    let live_relays = Item::RelayList
        .events(&args, &config, "", Mode::Publish)
        .unwrap();
    let live_servers = Item::ServerList
        .events(&args, &config, "", Mode::Publish)
        .unwrap();
    assert_eq!(
        live_relays[0].tags,
        [["r", "wss://outbox.example", "write"]]
    );
    assert_eq!(
        live_servers[0].tags,
        [["server", "https://blossom.example"]]
    );
}

#[test]
fn profile_live_includes_only_known_fields_in_standard_order() {
    let value = json!({
        "lud06":"LNURL", "lud16":"l@example.org", "website":"https://example.org",
        "nip05":"alice@example.org", "name":"A", "display_name":"Alice", "about":"",
        "picture":"https://example.org/p", "banner":"https://example.org/b", "other":"hidden"
    });
    let config = Config {
        profile: Some(value.clone()),
        ..Default::default()
    };
    let preview = Item::Profile
        .events(&args(), &config, "", Mode::Preview)
        .unwrap();
    assert_eq!(preview[0].content, value.to_string());
    let live = Item::Profile
        .events(&args(), &config, "", Mode::Publish)
        .unwrap();
    assert_eq!(
        live[0].content,
        concat!(
            r#"{"name":"A","display_name":"Alice","picture":"https://example.org/p","#,
            r#""banner":"https://example.org/b","website":"https://example.org","#,
            r#""nip05":"alice@example.org","lud16":"l@example.org","lud06":"LNURL"}"#
        )
    );
}

#[test]
fn missing_metadata_is_skipped_independently_for_preview() {
    let config = Config {
        publish_app_handler: true,
        publish_profile: true,
        publish_relay_list: true,
        publish_server_list: true,
        ..Default::default()
    };
    assert!(templates(&args(), &config, "").unwrap().is_empty());
    let config = Config {
        app_handler: Some(json!({"kinds":[]})),
        profile: Some(json!({})),
        ..config
    };
    assert_eq!(templates(&args(), &config, "").unwrap()[0].content, "{}");
    assert!(
        Item::Profile
            .events(&args(), &config, "", Mode::Publish)
            .is_err()
    );
    for item in [Item::Handler, Item::Recommendation] {
        let missing = item
            .events(&args(), &config, "", Mode::Publish)
            .unwrap_err();
        assert_eq!(
            missing.to_string(),
            format!("No event kinds specified for {}", item.name())
        );
        for site in [None, Some(String::new())] {
            let config = Config {
                id: site,
                app_handler: Some(json!({"kinds":[1]})),
                ..Default::default()
            };
            let missing = item
                .events(&args(), &config, "", Mode::Publish)
                .unwrap_err();
            assert!(missing.to_string().contains("requires 'id' field"));
        }
    }
}

#[tokio::test]
async fn announce_errors_before_network() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let args = announce_args(&path);
    assert_failure(run(&args).await);
    fs::write(&path, "{").unwrap();
    assert_failure(run(&args).await);
    fs::write(&path, r#"{"relays":[],"servers":[]}"#).unwrap();
    assert_failure(run(&args).await);
    let args = args.with("all", "true");
    assert_failure(run(&args.with("dry-run", "true")).await);
    assert_failure(run(&args.with("sec", "bad-secret")).await);
}

#[tokio::test]
async fn announce_preview_always_only_writes_unsigned_handler() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let output = dir.path().join("dry-run");
    fs::write(
        &path,
        r#"{"relays":[],"servers":[],"id":"blog","appHandler":{"kinds":[1,30023]}}"#,
    )
    .unwrap();
    for flag in ["all", "publish-app-handler", "publish-app-recommendation"] {
        let args = announce_args(&path)
            .with(flag, "true")
            .with("sec", "invalid")
            .with("dry-run", "true")
            .with("dry-run-output", output.to_str().unwrap())
            .with("dry-run-show-kinds", "31989,31990");
        run(&args).await.unwrap();
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
        let draft: Value =
            serde_json::from_slice(&fs::read(output.join("app-handler-31990.json")).unwrap())
                .unwrap();
        assert_eq!(
            draft,
            json!({
                "kind":31990, "created_at":1700000000, "content":"",
                "tags":[["d","blog"],["client","nsyte"],["k","1"],["k","30023"]]
            })
        );
    }
}

#[tokio::test]
async fn live_announce_sends_verified_handler_and_self_recommendations() {
    assert!(
        resolve::discovery_relays().is_empty(),
        "This test requires local discovery only"
    );
    let server = MockRelay::start(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let site = json!({
        "relays":server.relays(),"servers":[],"id":"blog","appHandler":{"kinds":[1,30023]}
    });
    fs::write(&path, site.to_string()).unwrap();
    let args = announce_args(&path)
        .with("all", "true")
        .with("sec", secret());
    run(&args).await.unwrap();
    let events = server.published();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [31990, 31989, 31989]
    );
    assert!(events.iter().all(relay::verify));
    assert!(events.iter().all(|e| e.created_at == 1700000000));
    for (event, kind) in events[1..].iter().zip(["1", "30023"]) {
        assert_eq!(event.tag("d"), Some(kind));
        assert_eq!(event.tags[1][1], format!("31990:{}:blog", events[0].pubkey));
        assert_eq!(event.pubkey, events[0].pubkey);
    }
    server.reject("blocked: test");
    assert_failure(run(&args.with("created-at", "1700000001")).await);
    relay::close().await;
}

#[tokio::test]
async fn live_deploy_metadata_is_root_only_and_items_fail_independently() {
    let server = MockRelay::start(vec![]).await;
    let signer = auth::from_secret(&secret()).await.unwrap();
    let args = args();
    let mut config = config();
    config.id = Some("blog".into());
    publish(&args, &config, &signer, &server.relays())
        .await
        .unwrap();
    assert!(server.published().is_empty());

    config.id = Some(String::new());
    publish(&args, &config, &signer, &server.relays())
        .await
        .unwrap();
    let first = server.published();
    assert_eq!(
        first.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [31990, 0, 10002, 10063]
    );
    assert!(first.iter().all(relay::verify));
    config.app_handler = None;
    config.profile = None;
    config.servers.clear();
    publish(
        &args.with("created-at", "1700000001"),
        &config,
        &signer,
        &server.relays(),
    )
    .await
    .unwrap();
    let all = server.published();
    assert_eq!(all.len(), 5);
    assert_eq!(all.last().unwrap().kind, 10002);
    relay::close().await;
}

#[tokio::test]
async fn relay_counts_exclude_rejections_and_repeated_acknowledgements() {
    let good = MockRelay::start(vec![]).await;
    let bad = MockRelay::start(vec![]).await;
    bad.reject("blocked: test");
    let signer = auth::from_secret(&secret()).await.unwrap();
    let drafts = Item::Recommendation
        .events(&args(), &config(), signer.pubkey(), Mode::Publish)
        .unwrap();
    assert!(send(&drafts, &[], &signer).await.is_err());
    let accepted = send(&drafts, &[good.url(), bad.url()], &signer)
        .await
        .unwrap();
    assert_eq!(accepted, 1);
    assert_eq!(good.published().len(), 2);
    relay::close().await;
}

#[tokio::test]
async fn announce_merges_cached_write_relays_and_honors_each_single_flag() {
    assert!(
        resolve::discovery_relays().is_empty(),
        "This test requires local discovery only"
    );
    let configured = MockRelay::start(vec![]).await;
    let outbox = MockRelay::start(vec![]).await;
    let inbox = MockRelay::start(vec![]).await;
    let secret = secret();
    let signer = auth::from_secret(&secret).await.unwrap();
    let listing = signer
        .sign(&Template {
            kind: 10002,
            created_at: 1700000000,
            tags: vec![
                vec!["r".into(), configured.url()],
                vec!["r".into(), outbox.url(), "write".into()],
                vec!["r".into(), inbox.url(), "read".into()],
            ],
            content: String::new(),
        })
        .await
        .unwrap();
    configured.replace(vec![listing]);
    let found = relay::query(
        &configured.relays(),
        json!({"authors":[signer.pubkey()],"kinds":[10002]}),
    )
    .await
    .unwrap();
    assert_eq!(found.len(), 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let site = json!({
        "relays":configured.relays(), "servers":[], "publishAppHandler":true,
        "appHandler":{"id":"root_app","kinds":[1,30023]}
    });
    fs::write(&path, site.to_string()).unwrap();
    let args = announce_args(&path).with("sec", secret);
    run(&args.with("publish-app-recommendation", "true"))
        .await
        .unwrap();
    assert_eq!(
        outbox
            .published()
            .iter()
            .map(|e| e.kind)
            .collect::<Vec<_>>(),
        [31989, 31989]
    );
    run(&args.with("publish-app-handler", "true"))
        .await
        .unwrap();
    assert_eq!(configured.published(), outbox.published());
    assert_eq!(configured.published().len(), 3);
    assert_eq!(configured.published()[2].kind, 31990);
    assert!(inbox.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn named_deploy_can_publish_handler_alone_and_empty_lists_are_nonfatal() {
    let server = MockRelay::start(vec![]).await;
    let signer = auth::from_secret(&secret()).await.unwrap();
    let mut site = Config {
        id: Some("blog".to_owned()),
        publish_app_handler: true,
        app_handler: Some(json!({"kinds":[42]})),
        ..Default::default()
    };
    publish(&args(), &site, &signer, &server.relays())
        .await
        .unwrap();
    assert_eq!(server.published()[0].tag("d"), Some("blog"));
    site.id = None;
    site.publish_relay_list = true;
    publish(&args(), &site, &signer, &server.relays())
        .await
        .unwrap();
    assert_eq!(server.published().len(), 1);
    relay::close().await;
}

#[tokio::test]
async fn signer_refusal_and_invalid_signatures_never_publish() {
    let relay = MockRelay::start(vec![]).await;
    auth::with_rejecting_bunker(1, async |url| {
        let signer = auth::from_secret(&url).await.unwrap();
        let drafts = Item::Handler
            .events(
                &args().with("created-at", "0"),
                &config(),
                signer.pubkey(),
                Mode::Publish,
            )
            .unwrap();
        assert_eq!(drafts[0].created_at, 0);
        let error = send(&drafts, &relay.relays(), &signer).await.unwrap_err();
        assert_eq!(error.to_string(), "request rejected");
    })
    .await;
    assert!(relay.published().is_empty());
    let error = deliver(&[Event::default()], &relay.relays())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Invalid signed Nostr event");
    assert!(relay.published().is_empty());
    relay::close().await;
}

#[test]
fn cli_handler_kinds_match_parse_int_even_outside_the_event_kind_range() {
    // The configuration schema constrains kinds to u16. CLI overrides are
    // serialized as tag text, including numeric prefixes and repeated kinds.
    let huge = "9".repeat(310);
    let list = format!(
        "100000000,-5,0XfffZ,-0,+7notes,13.9,7,nope,9007199254740993,1000000000000000128,999999999999999999999,-1000000000000000000001,{huge},-{huge}"
    );
    let args = args().with("handler-kinds", list);
    let config = config();
    let preview = templates(&args, &config, "").unwrap();
    let signed = Item::Handler
        .events(&args, &config, "", Mode::Publish)
        .unwrap();
    assert_eq!(preview[0], signed[0]);
    let kinds = preview[0]
        .tags
        .iter()
        .filter(|tag| tag[0] == "k")
        .map(|tag| tag[1].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            "100000000",
            "-5",
            "4095",
            "0",
            "7",
            "13",
            "7",
            "9007199254740992",
            "1000000000000000100",
            "1e+21",
            "-1e+21",
            "Infinity",
            "-Infinity"
        ]
    );
}

#[tokio::test]
async fn prompt_eof_stops_before_signer_setup_or_relay_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let server = MockRelay::start(vec![]).await;
    let project = json!({
        "relays":server.relays(), "servers":[], "id":"site", "appHandler":{"kinds":[1]}
    });
    fs::write(&path, project.to_string()).unwrap();
    let args = announce_args(&path)
        .with("all", "true")
        .with("prompt-sec", "true");
    let mut attempts = 0;
    let err = announce(&args, &StatusDisplay::new(), &mut |_, hidden| {
        assert!(hidden);
        attempts += 1;
        Ok(String::new())
    })
    .await
    .unwrap_err();
    assert_eq!(attempts, 3);
    assert_eq!(
        err.to_string(),
        "Failed to read a valid secret after 3 attempts."
    );
    assert!(server.frames().is_empty());
}

#[test]
fn configured_integral_numbers_preserve_decimal_exponent_and_negative_zero_forms() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(
        &path,
        r#"{
        "relays":[], "servers":[], "publishAppHandler":true,
        "appHandler":{"id":"reader","kinds":[1.0,3e2,-0]}
    }"#,
    )
    .unwrap();
    let config = config::read(&path).unwrap().unwrap();
    let preview = templates(&args(), &config, "").unwrap();
    assert_eq!(
        preview[0].tags,
        [
            ["d", "reader"],
            ["client", "nsyte"],
            ["k", "1"],
            ["k", "300"],
            ["k", "0"]
        ]
    );
    let recommendations = Item::Recommendation
        .events(&args(), &config, &"ab".repeat(32), Mode::Publish)
        .unwrap();
    assert_eq!(
        recommendations
            .iter()
            .map(|t| t.tags[0][1].as_str())
            .collect::<Vec<_>>(),
        ["1", "300", "0"]
    );
}

#[tokio::test]
async fn reject_credential_urls_before_writing_previews_or_publishing_lists() {
    let sink = MockRelay::start(vec![]).await;
    let signer = auth::from_secret(&secret()).await.unwrap();
    let mut site = config();
    for (field, private) in [
        ("relays", "wss://user:private-marker@relay.example"),
        (
            "servers",
            "https://blossom.example/path?access_token=private-marker",
        ),
    ] {
        let options = args().with(field, format!(" {}, {private}", sink.url()));
        let error = templates(&options, &site, "").unwrap_err().to_string();
        assert!(error.contains("credentials"));
        assert!(!error.contains("private-marker"));
        let error = publish(&options, &site, &signer, &sink.relays())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("private-marker"));

        let mut bad = site.clone();
        if field == "relays" {
            bad.relays.push(private.to_owned());
        } else {
            bad.servers.push(private.to_owned());
        }
        assert!(templates(&args(), &bad, "").is_err());
        assert!(
            publish(&args(), &bad, &signer, &sink.relays())
                .await
                .is_err()
        );
    }
    let private = "wss://relay.example/?api_key=private-marker".to_owned();
    let drafts = templates(&args(), &site, "").unwrap();
    let error = send(&drafts, &[sink.url(), private], &signer)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("credentials"));
    assert!(!error.to_string().contains("private-marker"));
    assert!(sink.frames().is_empty());

    site.relays = vec!["wss://relay.example/?room=public".into()];
    site.servers = vec!["https://blossom.example/public?format=webp".into()];
    let drafts = templates(&args(), &site, "").unwrap();
    assert_eq!(drafts[2].tags[0][1], site.relays[0]);
    assert_eq!(drafts[3].tags[0][1], site.servers[0]);
}

#[tokio::test]
async fn announce_rejects_private_urls_before_signer_setup_or_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let output = dir.path().join("preview");
    let args = announce_args(&path)
        .with("all", "true")
        .with("sec", "invalid")
        .with("dry-run-output", output.to_str().unwrap());
    for project in [
        json!({"relays":["wss://user:private-marker@relay.example"],"servers":[]}),
        json!({"relays":[], "servers":["https://server.example/?token=private-marker"]}),
        json!({"relays":[],"servers":[],"appHandler":{
            "id":"reader","kinds":[1],"icon":"https://user:private-marker@cdn.example/icon"
        }}),
        json!({"relays":[],"servers":[],"appHandler":{
            "id":"reader","kinds":[1],"platforms":{"web":{"patterns":[
                {"url":"https://site.example/e/<bech32>?api_key=private-marker"}
            ]}}
        }}),
    ] {
        fs::write(&path, project.to_string()).unwrap();
        for options in [args.clone(), args.with("dry-run", "true")] {
            let error = announce(&options, &StatusDisplay::new(), &mut auth::prompt::read)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), "Invalid configuration format");
            assert!(!output.exists());
        }
    }
}
