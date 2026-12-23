use super::*;
use crate::{files, relay::mock::MockRelay, ui::strip_ansi};
use axum::{Router, http::StatusCode, routing::get};
use rustic_applesauce::{
    EventTemplate,
    signers::{PrivateKeySigner, Signer},
};
use serde_json::Value;
use tokio::net::TcpListener;

fn tags(input: &[&[&str]]) -> Vec<Vec<String>> {
    input
        .iter()
        .map(|tag| tag.iter().copied().map(String::from).collect())
        .collect()
}

fn event(kind: u16, id: &str, time: u64, raw: &[&[&str]]) -> Event {
    Event {
        id: id.into(),
        kind,
        created_at: time,
        tags: tags(raw),
        ..Default::default()
    }
}

async fn signed(signer: &PrivateKeySigner, kind: u64, time: u64, raw: &[&[&str]]) -> Event {
    signer
        .sign_event(EventTemplate {
            kind,
            created_at: time,
            tags: tags(raw),
            content: if kind == 0 {
                r#"{"display_name":"Author"}"#.into()
            } else {
                String::new()
            },
        })
        .await
        .unwrap()
        .try_into()
        .unwrap()
}

fn command(tokens: &[&str]) -> Args {
    let absent = tempfile::tempdir().unwrap().path().join("config.json");
    Args::parse_from(tokens)
        .unwrap()
        .with("config", absent.to_str().unwrap())
}

async fn capture(args: &Args) -> (Result<()>, String) {
    let mut lines = vec![];
    let result = run_to(args, &mut |line| lines.push(strip_ansi(&line))).await;
    (result, lines.join("\n"))
}

fn exit_code(result: Result<()>) -> u8 {
    result.unwrap_err().downcast::<Exit>().unwrap().0
}

#[test]
fn filters_keep_path_boundaries_dot_extensions_and_optional_leading_slash() {
    assert_eq!(normalize_filter(None), None);
    assert_eq!(normalize_filter(Some("")), None);
    for (input, expected) in [
        ("blog", "blog/"),
        ("/posts/", "posts/"),
        ("/", "/"),
        ("/blog/v1.1", "blog/v1.1"),
        (".well-known/", ".well-known/"),
    ] {
        assert_eq!(normalize_filter(Some(input)).as_deref(), Some(expected));
    }
    for path in [
        "/styles.css",
        "styles.css",
        "styles.css.map",
        "/styles.css/extra",
    ] {
        assert!(matches_filter(path, "styles.css"));
    }
    for path in ["/styles.cssx", "/nested/styles.css", "/styles"] {
        assert!(!matches_filter(path, "styles.css"));
    }
    assert!(matches_filter("/blog/entry", "blog/"));
    assert!(!matches_filter("blogroll/entry", "blog/"));
    assert_eq!(site_type(Some("")), "root site");
}

#[test]
fn relay_selection_respects_overrides_and_both_fallback_flags() {
    let config = Config {
        relays: vec!["wss://RELAY.example".into(), "wss://relay.example/".into()],
        ..Default::default()
    };
    let list = command(&["ls"]);
    assert_eq!(list.command, "list");
    assert_eq!(initial_relays(&list, &config).unwrap(), config.relays);
    let sites = command(&["sites"]);
    assert_eq!(
        initial_relays(&sites, &config).unwrap(),
        ["wss://relay.example/"]
    );
    assert!(
        initial_relays(&list.with("relays", ""), &config)
            .unwrap()
            .is_empty()
    );
    assert!(initial_relays(&list.with("relays", "bad host"), &config).is_err());
    let custom = list.with("relays", "one.example, wss://one.example");
    for flag in ["use-fallbacks", "use-fallback-relays"] {
        let relays = initial_relays(&custom.with(flag, "true"), &config).unwrap();
        let all =
            unique(std::iter::once("wss://one.example/".into()).chain(crate::broadcast_relays()));
        assert_eq!(relays, all);
    }
}

#[tokio::test]
async fn relayless_listing_has_distinct_command_diagnostics() {
    let key = "a".repeat(64);
    let list = command(&["list", "--pubkey", &key]);
    assert_eq!(exit_code(run(&list).await), 1);
    let (result, text) = capture(&list).await;
    assert_eq!(exit_code(result), 1);
    assert_eq!(text, "No relays configured and fallbacks disabled.");
    let (result, text) = capture(&command(&["sites", "--pubkey", &key])).await;
    assert_eq!(exit_code(result), 1);
    assert_eq!(text, "✗ No relays configured and fallbacks disabled.");
    for (command_name, label) in [("list", "files"), ("sites", "sites")] {
        let args = command(&[command_name, "-p", "invalid"]);
        let error = run(&args).await.unwrap_err();
        assert!(error.to_string().starts_with(&format!(
            "Error listing {label}: Failed to resolve pubkey from --pubkey parameter: Invalid pubkey format: invalid"
        )));
    }
    relay::close().await;
}

#[tokio::test]
async fn relay_diagnostics_omit_query_parameters_without_changing_request_targets() {
    let source = MockRelay::start(vec![]).await;
    let key = PrivateKeySigner::new().public_key();
    let npub = resolve::npub(&key).unwrap();
    let endpoint = format!("{}?view=private", source.url());
    for name in ["list", "sites", "debug"] {
        let options = if name == "debug" {
            command(&[name, &npub, "-r", &endpoint])
        } else {
            command(&[name, "-p", &key, "-r", &endpoint])
        };
        let (result, text) = capture(&options).await;
        if name == "sites" {
            result.unwrap();
        } else {
            assert_eq!(exit_code(result), 1);
        }
        assert!(text.contains(&source.url()), "{text}");
        assert!(!text.contains("view=private"));
        assert_eq!(options.get("relays"), Some(endpoint.as_str()));
    }
    assert!(source.frames().iter().any(|frame| frame[0] == "REQ"));
    assert!(source.published().is_empty());
    relay::close().await;
}

#[test]
fn missing_and_filtered_file_sets_do_not_emit_totals() {
    let mut lines = vec![];
    let found = |event| {
        Ok(Some(Seen {
            event,
            relays: vec![],
        }))
    };
    let mut out = |line: String| lines.push(strip_ansi(&line));
    show_files(found(Event::default()), "root site", None, &mut out).unwrap();
    let manifest = event(ROOT_KIND, "site", 0, &[&["path", "/index.html", "abc"]]);
    show_files(found(manifest), "root site", Some("blog/"), &mut out).unwrap();
    let error = show_files(
        Err(anyhow::anyhow!("query failed")),
        "root site",
        None,
        &mut out,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "query failed");
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[3], "No files found in this manifest.");
    assert_eq!(lines[7], "No files found matching path: blog/");
    assert!(!lines.iter().any(|line| line.contains("Total files:")));
}

#[tokio::test]
async fn list_follows_trusted_hint_and_draws_the_winning_named_site() {
    let signer = PrivateKeySigner::new();
    let time = crate::now();
    let winner = signed(
        &signer,
        35128,
        time,
        &[
            &["d", "docs"],
            &["path", "/blog/post/index.html", "x"],
            &["path", "blog/index.html", "y"],
            &["path", "/favicon.ico", "z"],
        ],
    )
    .await;
    let hint = MockRelay::start(vec![winner.clone()]).await;
    let first = signed(
        &signer,
        35128,
        time - 10,
        &[
            &["d", "docs"],
            &["relay", &hint.url()],
            &["path", "/older", "old"],
        ],
    )
    .await;
    let source = MockRelay::start(vec![first]).await;
    let args = command(&[
        "ls",
        "/blog",
        "-d",
        "docs",
        "-p",
        &winner.pubkey,
        "-r",
        &source.url(),
    ]);
    let (result, text) = capture(&args).await;
    result.unwrap();
    let owner = ui::truncate_hash(&resolve::npub(&winner.pubkey).unwrap());
    let divider = "─".repeat(80);
    let age = ui::manifest_age(&winner.id, time);
    assert_eq!(
        text,
        format!(
            r#"Listing files for named site "docs" owned by {owner} on relays: {}
Filtering by path: blog/

Manifest:
{age}
{divider}
Files:
blog/
├─ post/
│  └─ index.html
└─ index.html
{divider}
Total files: 2"#,
            source.url()
        )
    );
    assert!(
        hint.frames()
            .iter()
            .any(|f| f[0] == "REQ" && f[2]["#d"] == json!(["docs"]))
    );

    let root = command(&["list", "-p", &winner.pubkey, "-r", &source.url()]);
    let (result, text) = capture(&root).await;
    assert_eq!(exit_code(result), 1);
    assert!(text.ends_with("No manifest event found for root site"));
    assert!(hint.published().is_empty() && source.published().is_empty());
    relay::close().await;
}

#[test]
fn newest_site_per_address_retains_first_seen_ties_and_skips_empty_names() {
    let events = [
        event(ROOT_KIND, "old root", 1, &[]),
        event(NAMED_KIND, "old blog", 2, &[&["d", "blog"]]),
        event(NAMED_KIND, "new shop", 5, &[&["d", "shop"]]),
        event(NAMED_KIND, "new blog", 4, &[&["d", "blog"]]),
        event(ROOT_KIND, "new root", 4, &[]),
        event(ROOT_KIND, "tied root", 4, &[]),
        event(NAMED_KIND, "tied blog", 4, &[&["d", "blog"]]),
        event(NAMED_KIND, "empty", 6, &[&["d", ""]]),
        event(NAMED_KIND, "missing", 6, &[]),
        event(0, "profile", 7, &[]),
    ]
    .map(|event| Seen {
        event,
        relays: vec![],
    });
    let ids = latest_sites(&events)
        .iter()
        .map(|event| event.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["new shop", "new root", "new blog"]);
}

#[test]
fn site_descriptions_match_js_utf16_limits_and_failed_query_is_a_warning() {
    for (text, expected) in [
        ("💡".repeat(30), "💡".repeat(30)),
        ("💡".repeat(31), format!("{}�...", "💡".repeat(28))),
        ("é".repeat(61), format!("{}...", "é".repeat(57))),
    ] {
        let site = event(ROOT_KIND, "id", 1, &[&["description", &text]]);
        assert_eq!(description(&site), expected);
    }
    let mut lines = vec![];
    show_sites(Err(anyhow::anyhow!("offline")), &mut |line| {
        lines.push(strip_ansi(&line))
    });
    assert_eq!(
        lines,
        [
            "Warning: Error fetching events: offline",
            "\nNo sites found for this pubkey."
        ]
    );
}

#[tokio::test]
async fn sites_includes_cached_outboxes_and_lines_up_named_and_root_rows() {
    let signer = PrivateKeySigner::new();
    let name = "long-identifier-for-a-named-site";
    let named = signed(
        &signer,
        35128,
        20,
        &[
            &["d", name],
            &["title", "Named"],
            &["description", "A test site"],
            &["path", "/index.html", "abc"],
            &["path", "/other", "abc"],
        ],
    )
    .await;
    let root = signed(&signer, 15128, 10, &[]).await;
    let outbox = MockRelay::start(vec![named.clone()]).await;
    let source = MockRelay::start(vec![
        root.clone(),
        signed(&signer, 10002, 1, &[&["r", &outbox.url(), "write"]]).await,
    ])
    .await;
    relay::query(&source.relays(), json!({"kinds":[10002]}))
        .await
        .unwrap();
    let args = command(&["sites", "-p", &root.pubkey, "-r", &source.url()]);
    let (result, text) = capture(&args).await;
    result.unwrap();
    let owner = ui::truncate_hash(&resolve::npub(&root.pubkey).unwrap());
    let divider = "─".repeat(100);
    let indent = " ".repeat(7 + name.len());
    let root_indent = " ".repeat(20);
    assert_eq!(
        text,
        format!(
            r#"Fetching outbox relays for {owner}
Fetching sites for {owner} from relays: {} {}

Found 2 site(s):
{divider}

NAMED:{name} Named
{indent}A test site
{indent}Files: 2 | Updated: {}
{indent}Event ID: {}

ROOT                Untitled
{root_indent}No description
{root_indent}Files: 0 | Updated: {}
{root_indent}Event ID: {}

{divider}"#,
            source.url(),
            outbox.url(),
            ui::timestamp(20),
            named.id,
            ui::timestamp(10),
            root.id
        )
    );
    relay::close().await;
}

async fn server() -> (String, tokio::task::JoinHandle<std::io::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/", get(async || "ok"))
        .route("/bad", get(async || StatusCode::SERVICE_UNAVAILABLE))
        .route("/{hash}", get(async || "fixture data"));
    let task = tokio::spawn(axum::serve(listener, app).into_future());
    (url, task)
}

fn configured(config: Value, tokens: &[&str]) -> (tempfile::TempDir, Args) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();
    let args = command(tokens).with("config", path.to_str().unwrap());
    (dir, args)
}

#[tokio::test]
async fn debug_validates_target_and_relay_configuration() {
    let npub = resolve::npub(&"bb".repeat(32)).unwrap();
    for (tokens, reason) in [
        (
            vec!["debug"],
            "No npub provided and no bunkerPubkey in config",
        ),
        (vec!["debug", "not-an-npub"], "Invalid npub:"),
        (
            vec!["debug", &npub],
            "No relays configured and none provided via --relays",
        ),
    ] {
        assert!(
            run(&command(&tokens))
                .await
                .unwrap_err()
                .to_string()
                .starts_with(reason)
        );
    }
    for (input, message) in [
        (
            "invalid",
            "Input string must contain hex characters in even length",
        ),
        (
            "zz",
            "Input string must contain hex characters in even length",
        ),
        ("aa", "Invalid public key"),
    ] {
        let (_dir, args) = configured(json!({"bunkerPubkey":input}), &["debug"]);
        assert_eq!(run(&args).await.unwrap_err().to_string(), message);
    }
    let (dir, args) = configured(json!({}), &["debug"]);
    assert!(
        run(&args.with("config", dir.path().to_str().unwrap()))
            .await
            .unwrap_err()
            .to_string()
            .contains("No npub provided")
    );
}

#[tokio::test]
async fn debug_checks_profile_relays_integrity_lists_handlers_and_event_details() {
    let signer = PrivateKeySigner::new();
    let (url, server_task) = server().await;
    let hash = files::hash(b"fixture data");
    let site = signed(
        &signer,
        35128,
        2,
        &[
            &["d", "blog"],
            &["x", &hash],
            &["path", "/a", "1"],
            &["path", "/b", "2"],
            &["path", "/c", "3"],
            &["path", "index.html", &hash],
        ],
    )
    .await;
    let extra = MockRelay::start(vec![
        site.clone(),
        signed(&signer, 31989, 3, &[&["d", "1"]]).await,
        signed(&signer, 31990, 4, &[&["d", "app"]]).await,
    ])
    .await;
    let profile = signed(&signer, 0, 5, &[]).await;
    let list = signed(&signer, 10002, 6, &[&["r", &extra.url()]]).await;
    let servers = signed(&signer, 10063, 7, &[&["server", &format!("{url}/")]]).await;
    let source = MockRelay::start(vec![
        profile.clone(),
        list.clone(),
        servers.clone(),
        signed(&signer, 10002, 1, &[]).await,
    ])
    .await;
    let (_dir, args) = configured(
        json!({"bunkerPubkey":site.pubkey, "servers":[url], "relays":source.relays()}),
        &["debug", "--verbose", "--show-events"],
    );
    let (result, text) = capture(&args).await;
    result.unwrap();
    for expected in [
        "=== NSITE DEBUG REPORT ===",
        "✓ Profile found",
        "\"display_name\": \"Author\"",
        "✓ Found 1 relays in kind 10002",
        "Using 2 total relays for further checks",
        "Checking 1 servers from config...",
        "Available (1/1 files found) ✓ Hash verified",
        &format!(" [{}...]", &hash[..8]),
        "Config and published server lists match",
        "Found 1 site manifest event(s)",
        "Total files across all manifests: 4",
        "named site \"blog\" (4 files)",
        "    - /a",
        "    ... and 1 more files",
        "Found 2 app handler events",
        "1 app recommendations (kind 31989)",
        "1 app announcements (kind 31990)",
        "=== EVENT DETAILS ===",
        "=== SUMMARY ===",
        "✓ All checks passed!",
        "Debug complete.",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    for event in [profile, list, servers, site] {
        assert!(text.contains(&serde_json::to_string_pretty(&event).unwrap()));
    }
    assert!(!text.contains("Fetching /index.html event..."));
    let queries = source
        .frames()
        .into_iter()
        .filter(|f| f[0] == "REQ")
        .map(|f| f[2].clone())
        .collect::<Vec<_>>();
    let kinds: Vec<_> = queries.iter().map(|f| f["kinds"].clone()).collect();
    assert_eq!(
        kinds,
        [
            json!([0]),
            json!([10002]),
            json!([15128, 35128]),
            json!([10063]),
            json!([31989, 31990])
        ]
    );
    let limits: Vec<_> = queries.iter().map(|f| f["limit"].as_u64()).collect();
    assert_eq!(limits, [Some(1), Some(10), None, Some(10), Some(20)]);
    assert!(
        extra
            .frames()
            .iter()
            .all(|f| f[0] != "REQ" || f[2]["kinds"] != json!([10063]))
    );
    server_task.abort();
    relay::close().await;
}

#[tokio::test]
async fn debug_distinguishes_critical_issues_from_optional_checks_and_retries_index() {
    let pubkey = "aa".repeat(32);
    let npub = resolve::npub(&pubkey).unwrap();
    let relay = MockRelay::start(vec![]).await;
    let args = command(&["debug", &npub, "--relays", &relay.url(), "--show-events"]);
    let (result, text) = capture(&args).await;
    assert_eq!(exit_code(result), 1);
    assert!(text.contains("✗ No relay list (kind 10002) found"));
    assert!(text.contains("✗ No blossom servers configured"));
    assert!(text.contains("No published server list (kind 10063) found"));
    assert!(text.contains("Fetching /index.html event..."));
    assert!(text.contains("Note: No /index.html file found in nsite events"));
    assert!(text.ends_with(
        r#"Critical Issues:
  ✗ No relay list found (kind 10002) - cannot discover user's relays

Warnings:
  ⚠ No profile found (kind 0)
  ⚠ No site manifest events found (kinds 15128, 35128) - no files uploaded yet
  ⚠ No app handler events found - optional for discovery

Debug complete."#
    ));
    assert!(relay.frames().iter().any(|frame| frame[0] == "REQ"
        && frame[2]["kinds"] == json!([15128, 35128])
        && frame[2]["limit"] == 10));
    relay::close().await;
}

#[tokio::test]
async fn debug_warning_only_succeeds_and_broken_configured_servers_fail() {
    let signer = PrivateKeySigner::new();
    let source = MockRelay::start(vec![]).await;
    let list = signed(&signer, 10002, 1, &[&["r", &source.url()]]).await;
    let npub = resolve::npub(&list.pubkey).unwrap();
    let servers = signed(
        &signer,
        10063,
        2,
        &[&["server", "https://published.example"]],
    )
    .await;
    source.replace(vec![list, servers]);
    let (result, text) = capture(&command(&["debug", &npub, "-r", &source.url()])).await;
    result.unwrap();
    assert!(text.contains("Warnings:"));
    assert!(!text.contains("Critical Issues:"));
    assert!(!text.contains("=== EVENT DETAILS ==="));
    let (url, task) = server().await;
    let (_dir, args) = configured(
        json!({"servers":[format!("{url}/bad")], "relays":source.relays()}),
        &["debug", &npub],
    );
    let (result, text) = capture(&args).await;
    assert_eq!(exit_code(result), 1);
    assert!(text.contains("Server error: 503"));
    assert!(text.contains("Servers in config but not published:"));
    assert!(text.contains("Servers published but not in config: https://published.example"));
    assert!(text.contains("All blossom servers are unavailable - blobs cannot be served"));
    task.abort();
    relay::close().await;
}

#[tokio::test]
async fn debug_continues_after_bad_relays_and_detects_empty_relay_tags() {
    let signer = PrivateKeySigner::new();
    let empty = signed(&signer, 10002, 1, &[]).await;
    let npub = resolve::npub(&empty.pubkey).unwrap();
    let relay = MockRelay::start(vec![empty]).await;
    let (result, text) = capture(&command(&["debug", &npub, "-r", &relay.url()])).await;
    assert_eq!(exit_code(result), 1);
    assert!(text.contains("Found 0 relays in kind 10002"));
    let (_dir, args) = configured(json!({"relays":["file:///tmp/invalid"]}), &["debug", &npub]);
    let (result, text) = capture(&args).await;
    assert_eq!(exit_code(result), 1);
    assert!(text.ends_with("Debug complete."));
    relay::close().await;
}

#[test]
fn raw_relay_controls_do_not_enter_terminal_file_or_site_rows() {
    let bad = "fake\x1b[2Jname\r\n";
    let row = list_tree(&[bad.into()]).pop().unwrap();
    assert_eq!(row.path, bad);
    assert_eq!(row.display_name(), "fake�[2Jname��");
    let site = event(
        NAMED_KIND,
        "site",
        1,
        &[&["d", bad], &["title", bad], &["description", bad]],
    );
    let mut lines = vec![];
    show_sites(
        Ok(vec![Seen {
            event: site,
            relays: vec![],
        }]),
        &mut |line| lines.push(line),
    );
    let text = lines.join("\n");
    assert!(!text.contains(bad));
    assert_eq!(text.matches("fake�[2Jname��").count(), 3);
}

#[tokio::test]
async fn malformed_config_and_relay_arguments_stop_before_any_queries() {
    let signer = PrivateKeySigner::new();
    let identity = signed(&signer, 0, 0, &[]).await;
    let npub = resolve::npub(&identity.pubkey).unwrap();
    let (dir, invalid) = configured(json!({"servers":42}), &["list", "-p", &identity.pubkey]);
    assert!(capture(&invalid).await.0.is_err());
    let args =
        command(&["list", "-p", &identity.pubkey]).with("config", dir.path().to_str().unwrap());
    assert!(capture(&args).await.0.is_err());

    for tokens in [vec!["debug", &npub], vec!["sites", "-p", &identity.pubkey]] {
        let args = command(&tokens).with("relays", "bad host");
        let (result, output) = capture(&args).await;
        assert!(output.is_empty());
        assert_eq!(
            result.unwrap_err().to_string(),
            "Invalid relay URL: bad host"
        );
    }
}

#[tokio::test]
async fn malformed_signed_profile_and_server_list_report_errors_in_their_own_sections() {
    let signer = PrivateKeySigner::new();
    let profile: Event = signer
        .sign_event(EventTemplate {
            kind: 0,
            created_at: 1,
            tags: vec![],
            content: "not JSON".into(),
        })
        .await
        .unwrap()
        .try_into()
        .unwrap();
    let npub = resolve::npub(&profile.pubkey).unwrap();
    let source = MockRelay::start(vec![profile]).await;
    let (_dir, args) = configured(
        json!({"servers":[], "relays":source.relays()}),
        &["debug", &npub],
    );
    let (result, output) = capture(&args).await;
    assert!(result.is_err());
    assert!(output.ends_with("1. Checking profile (kind 0)..."));
    source.replace(vec![
        signed(&signer, 10063, 2, &[&["server", "invalid server"]]).await,
    ]);
    let (result, output) = capture(&args).await;
    assert_eq!(
        result.unwrap_err().to_string(),
        "Invalid URL: 'invalid server'"
    );
    assert!(output.ends_with("Found published server list with 1 servers"));
    relay::close().await;
}
