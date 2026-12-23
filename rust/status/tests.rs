use super::*;
use crate::{
    Config, Event, auth,
    relay::{Seen, mock::MockRelay},
};
use axum::{Router, http::StatusCode, routing::head};
use tokio::net::TcpListener;

async fn test_signer() -> auth::Signer {
    let secret = zeroize::Zeroizing::new(nostr::SecretKey::generate().to_secret_hex());
    auth::from_secret(&secret).await.unwrap()
}

/// Run a single-blob HTTP server and return a future that shuts it down cleanly.
async fn serve_blob(path: &str) -> (String, impl Future<Output = ()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let app = Router::new().route(path, head(|| async { StatusCode::OK }));
    let (shutdown, stopping) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopping.await;
            })
            .await
            .unwrap();
    });
    (url, async move {
        shutdown.send(()).unwrap();
        task.await.unwrap();
    })
}

fn file(path: &str, hash: &str, available: &[usize]) -> CheckedFile {
    CheckedFile {
        entry: FileEntry {
            path: path.into(),
            sha256: hash.into(),
            ..Default::default()
        },
        available: available.to_vec(),
    }
}

fn seen(id: &str, relays: &[&str], files: &[CheckedFile]) -> Seen {
    Seen {
        event: Event {
            id: id.into(),
            created_at: crate::now() + 60,
            tags: files
                .iter()
                .map(|file| {
                    vec![
                        "path".into(),
                        file.entry.path.clone(),
                        file.entry.sha256.clone(),
                    ]
                })
                .collect(),
            ..Default::default()
        },
        relays: relays.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn relay_counts_deduplicate_repeated_versions_and_sort_ties() {
    let events = [
        seen("latest", &["c", "a", "c"], &[]),
        seen("latest", &["b", "c"], &[]),
        seen("older", &["c"], &[]),
        seen("unseen", &[], &[]),
    ];
    assert_eq!(
        report::relay_summary(&events),
        [("c", 2), ("a", 1), ("b", 1)]
    );
}

#[test]
fn hints_win_over_equivalent_user_servers() {
    let servers = Servers::new(
        &[
            "https://hint.example".into(),
            "https://shared.example/".into(),
            "hint.example/path".into(),
        ],
        &[
            "https://SHARED.example/path".into(),
            "user.example".into(),
            "https://user.example/".into(),
        ],
    )
    .unwrap();
    assert_eq!(
        servers.hints(),
        ["https://hint.example/", "https://shared.example/"]
    );
    assert_eq!(servers.additional(), ["https://user.example/"]);
    assert_eq!(
        servers.all,
        [
            "https://hint.example/",
            "https://shared.example/",
            "https://user.example/"
        ]
    );
    assert!(Servers::new(&["bad host".into()], &[]).is_err());
    assert!(Servers::new(&[], &["bad host".into()]).is_err());
}

#[test]
fn masking_credentials_preserves_per_endpoint_counts() {
    let files = [file("/file", "abc", &[0])];
    let history = [seen(
        "current",
        &[
            "wss://one.example/?token=secret",
            "wss://user:secret@two.example/",
        ],
        &files,
    )];
    let servers = Servers {
        all: vec![
            "https://first:secret@one.example/".into(),
            "https://second:secret@two.example/".into(),
        ],
        hint_count: 2,
    };
    let report = report::render(&history[0].event, &history, &servers, &files, None, false);
    let output = ui::strip_ansi(&report);
    assert!(!output.contains("secret"));
    assert_eq!(output.matches("wss://one.example/").count(), 2);
    assert_eq!(output.matches("[redacted URL]").count(), 6);
    assert!(output.contains("100% | 1 ok"));
    assert!(output.contains("100% | 0 ok, 1 fail"));
    assert!(output.contains("Files available on 1 checked server(s)"));
}

#[test]
fn report_shows_all_versions_sorted_sources_and_separate_progress_bars() {
    let files = [file("/a", "abc", &[0, 2]), file("/b", "def", &[2])];
    let history = [
        seen("current", &["wss://b/", "wss://a/"], &files),
        seen("previous", &["wss://b/"], &files[..1]),
    ];
    let servers = Servers::new(
        &["https://a".into(), "https://b".into()],
        &["https://u".into()],
    )
    .unwrap();
    let output = report::render(&history[0].event, &history, &servers, &files, None, false);
    let short = "─".repeat(80);
    let long = "─".repeat(100);
    let bar = "█".repeat(20);
    assert_eq!(
        ui::strip_ansi(&output),
        format!(
            r#"
Current Manifest:
current (just now)
{short}
Manifest Relay Coverage:
  ▲ wss://b/ (2 versions)
  ▼ wss://a/ (1 version)

Manifest Hint Servers:
  ■ https://a/
  ● https://b/

Additional User Blossom Servers:
  ◆ https://u/

Manifest Versions:
  latest current (just now) (2 files)
    seen on: wss://a/, wss://b/
  older #1 previous (just now) (1 files)
    seen on: wss://b/
{long}
Files on Manifest Hint Servers:
  ■ a [{bar}] 100% | 1 ok, 1 fail
  ● b [{bar}] 100% | 0 ok, 2 fail

Files on Additional User Servers:
  ■ u [{bar}] 100% | 2 ok
Use --full to show the full file list.
{long}

Summary:
Total files: 2
Manifest versions found on 2 relay(s)
Manifest hint servers: 2
Additional user servers: 1
Files available on 2 checked server(s)
Manifest versions found: 2"#
        )
    );
    assert!(output.contains(&ui::relay_color(1, "wss://a/")));
    assert!(output.contains(&ui::relay_color(0, "wss://b/")));
    assert!(output.contains(&ui::server_color(2, "◆")));
}

#[test]
fn full_tree_aligns_columns_and_truncates_file_hashes() {
    let files = [
        file("/index.html", "short", &[]),
        file("/assets/theme/style.css", "1234567890abcdefabcdef", &[0, 1]),
        file("/assets/z.js", "js", &[1]),
    ];
    let event = seen("latest", &[], &files).event;
    let servers = Servers::new(
        &["https://example.com".into()],
        &["https://other.example".into()],
    )
    .unwrap();
    let output = ui::strip_ansi(&report::render(&event, &[], &servers, &files, None, true));
    let divider = "─".repeat(100);
    assert!(
        output.contains(&format!(
            r#"Files:
{divider}
   assets/
   ├─ theme/
■● │  └─ style.css [12345678...efabcdef]
●  └─ z.js [js]
   index.html [short]
{divider}"#
        )),
        "{output}"
    );
    assert!(!output.contains("Use --full"));
    assert!(!output.contains("Manifest Relay Coverage:"));
    assert!(output.contains("Total files: 3"));
}

#[test]
fn no_hints_empty_manifests_and_path_misses_have_distinct_messages() {
    let files = [file("/index.html", "hash", &[])];
    let history = [seen("current", &[], &files)];
    let event = &history[0].event;
    let none = Servers::default();
    let user = Servers::new(&[], &["u.example".into()]).unwrap();
    let show = |servers: &Servers, files: &[CheckedFile], filter: Option<&str>, full| {
        ui::strip_ansi(&report::render(
            event, &history, servers, files, filter, full,
        ))
    };
    let additional = show(&user, &files, None, false);
    assert!(additional.contains("Manifest Hint Servers:\n  None listed on the current manifest."));
    assert!(additional.contains("No server hints listed on the current manifest."));
    assert!(additional.contains("Files on Additional User Servers:"));
    assert!(additional.contains("0 ok, 1 fail"));
    assert!(!additional.contains("seen on:"));
    let empty = show(&none, &[], None, true);
    assert!(empty.contains("No files found in this manifest."));
    assert!(!empty.contains("Hint Servers:"));
    let missing = show(&none, &[], Some("assets/"), false);
    assert!(missing.contains("No files found matching path: assets/"));
    assert!(!missing.contains("Use --full"));
    assert!(missing.contains("Total files: 0"));
    assert!(show(&none, &files, None, true).contains("\n  index.html [hash]\n"));
    let no_servers = show(&none, &files, None, false);
    assert!(no_servers.contains("Use --full"));
    assert!(!no_servers.contains("No server hints"));
}

#[test]
fn path_filters_have_directory_and_extension_boundaries() {
    for (input, expected) in [
        (None, None),
        (Some(""), None),
        (Some("/assets"), Some("assets/")),
        (Some("assets/"), Some("assets/")),
        (Some("/a.js"), Some("a.js")),
    ] {
        assert_eq!(normalize_filter(input).as_deref(), expected);
    }
    assert!(matches_filter("/assets/nested/index.css", "assets/"));
    assert!(!matches_filter("assets-old/index.css", "assets/"));
    for name in ["a.js", "/a.js.map", "/a.js/child"] {
        assert!(matches_filter(name, "a.js"));
    }
    assert!(!matches_filter("a.json", "a.js"));
}

#[tokio::test]
async fn refuses_unconfigured_relays_even_with_an_explicit_author() {
    let key = nostr::Keys::generate().public_key().to_hex();
    let args = Args::parse_from(["status", "--no-config", "-p", &key]).unwrap();
    let mut output = Vec::new();
    let error = inspect(&args, &mut |line| output.push(ui::strip_ansi(&line)))
        .await
        .unwrap_err();
    assert_eq!(error.downcast_ref::<Exit>().unwrap().0, 1);
    assert_eq!(output, ["No relays configured and fallbacks disabled."]);
    let error = run(&args).await.unwrap_err();
    assert_eq!(error.downcast_ref::<Exit>().unwrap().0, 1);

    let configured = Config {
        relays: vec!["wss://one".into(), "wss://one/".into()],
        ..Default::default()
    };
    assert_eq!(initial_relays(&args, &configured).unwrap(), ["wss://one/"]);
    assert_eq!(
        initial_relays(&args.with("relays", "two.example"), &configured).unwrap(),
        ["wss://two.example/"]
    );
    for flag in ["--use-fallbacks", "--use-fallback-relays"] {
        let options = Args::parse_from(["status", flag]).unwrap();
        assert_eq!(
            initial_relays(&options, &Config::default()).unwrap(),
            rustic_applesauce::helpers::relay_set(crate::broadcast_relays())
        );
    }
    let error = run(&args.with("relays", "bad host")).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Error checking site status: Invalid relay URL: bad host"
    );
}

#[tokio::test]
async fn missing_manifest_names_the_inspected_site() {
    let relay = MockRelay::start(vec![]).await;
    let key = nostr::Keys::generate().public_key().to_hex();
    let args = Args::parse_from(["status", "--no-config", "-p", &key, "-r", &relay.url()]).unwrap();
    let mut output = Vec::new();
    let error = inspect(&args, &mut |line| output.push(ui::strip_ansi(&line)))
        .await
        .unwrap_err();
    assert_eq!(error.downcast_ref::<Exit>().unwrap().0, 1);
    assert!(output[0].starts_with("Checking status for root site owned by "));
    assert_eq!(output[1], "No manifest event found for root site");
    assert!(relay.published().is_empty());
    relay::close().await;
}

#[tokio::test(start_paused = true)]
async fn timeout_marks_a_slow_file_unavailable() {
    // Keep an HTTP socket open without ever replying. Advance virtual time in
    // one step so the enclosing file deadline expires before any retry.
    let without_servers = check_files(vec![file("/demo", "a", &[]).entry], &[]).await;
    assert!(without_servers[0].available.is_empty());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let servers = [format!("http://{}/", listener.local_addr().unwrap())];
    let checks = check_files(vec![file("/demo", "a", &[]).entry], &servers);
    tokio::pin!(checks);
    assert!(futures_util::poll!(&mut checks).is_pending());
    tokio::time::advance(BLOSSOM_CHECK_TIMEOUT).await;
    let files = checks.await;
    assert!(files[0].available.is_empty());
}

#[tokio::test]
async fn local_relay_and_blossom_report_filtered_files_and_configured_name() {
    let (server, shutdown) = serve_blob("/available").await;

    let signer = test_signer().await;
    let mut project = Config {
        id: Some("docs".into()),
        servers: vec![server.clone()],
        bunker_pubkey: Some(signer.pubkey().into()),
        ..Default::default()
    };
    let entries = vec![
        file("/assets/style.css", "available", &[]).entry,
        file("/assets/missing.css", "absent", &[]).entry,
        file("/index.html", "available", &[]).entry,
    ];
    let version = signer
        .sign(&manifest::site(&entries, &project, crate::now()))
        .await
        .unwrap();
    let older = signer
        .sign(&manifest::site(&entries[..1], &project, crate::now() - 300))
        .await
        .unwrap();
    let root = signer
        .sign(&manifest::site(&[], &Config::default(), crate::now()))
        .await
        .unwrap();
    let relay = MockRelay::start(vec![older.clone(), version.clone(), root.clone()]).await;
    project.relays = relay.relays();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
    let args = Args::parse_from([
        "status",
        "/assets",
        "--config",
        path.to_str().unwrap(),
        "--full",
    ])
    .unwrap();
    let mut output = Vec::new();
    inspect(&args, &mut |line| output.push(ui::strip_ansi(&line)))
        .await
        .unwrap();
    assert!(output[0].starts_with("Checking status for named site \"docs\" owned by "));
    assert!(output[0].ends_with(&relay.url()));
    assert_eq!(output[1], "Filtering by path: assets/");
    assert_eq!(output[2], "Checking 1 blossom server(s)...");
    let report = &output[3];
    assert!(report.contains(&version.id), "{report}");
    assert!(report.contains(&older.id), "{report}");
    assert!(
        report.contains(&format!("▲ {} (2 versions)", relay.url())),
        "{report}"
    );
    assert!(report.contains(&format!("■ {server}")));
    assert!(report.contains("  ├─ missing.css [absent]"), "{report}");
    assert!(report.contains("■ └─ style.css [available]"));
    assert!(!report.contains("index.html"));
    assert!(report.contains("Total files: 2"));
    assert!(report.contains("Files available on 1 checked server(s)"));
    assert!(report.ends_with("Manifest versions found: 2"));

    output.clear();
    let mut root_args = args.with("name", "");
    root_args.positional.clear();
    inspect(&root_args, &mut |line| output.push(ui::strip_ansi(&line)))
        .await
        .unwrap();
    assert!(output[0].starts_with("Checking status for root site owned by "));
    assert_eq!(output.len(), 2);
    assert!(output[1].contains(&root.id));
    assert!(output[1].contains("No files found in this manifest."));
    assert!(output[1].contains("Manifest hint servers: 0"));

    output.clear();
    let override_name = args.with("name", "other");
    let err = inspect(&override_name, &mut |line| {
        output.push(ui::strip_ansi(&line))
    })
    .await
    .unwrap_err();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    assert_eq!(
        output.last().unwrap(),
        "No manifest event found for named site \"other\""
    );
    assert!(relay.published().is_empty());
    relay::close().await;
    shutdown.await;
}

#[tokio::test]
async fn root_summary_follows_historical_relay_hints_and_checks_the_user_list() {
    // The latest trusted manifest has no server or relay tags. An older
    // version adds a relay to history only, and the user's list supplies
    // the only Blossom origin for the current file.
    let (url, shutdown) = serve_blob("/reachable").await;

    let signer = test_signer().await;
    let now = crate::now();
    let archived = signer
        .sign(&manifest::site(&[], &Config::default(), now - 120))
        .await
        .unwrap();
    let archive = MockRelay::start(vec![archived.clone()]).await;
    let previous_config = Config {
        relays: archive.relays(),
        ..Default::default()
    };
    let previous = signer
        .sign(&manifest::site(&[], &previous_config, now - 60))
        .await
        .unwrap();
    let entry = file("/index.html", "reachable", &[]).entry;
    let current = signer
        .sign(&manifest::site(&[entry], &Config::default(), now))
        .await
        .unwrap();
    let user_list = signer
        .sign(&crate::Template {
            kind: 10063,
            created_at: now,
            tags: vec![
                vec!["server".into(), url.clone()],
                vec!["server".into(), format!("{url}nested/path")],
            ],
            ..Default::default()
        })
        .await
        .unwrap();
    let primary = MockRelay::start(vec![user_list, current.clone(), previous.clone()]).await;
    let author = signer.pubkey();
    relay::query(
        &primary.relays(),
        serde_json::json!({"authors": [author], "kinds":[10063]}),
    )
    .await
    .unwrap();
    let args = Args::parse_from([
        "status",
        "--no-config",
        "--pubkey",
        author,
        "--relays",
        &primary.url(),
    ])
    .unwrap();
    let mut output = Vec::new();
    inspect(&args, &mut |line| output.push(ui::strip_ansi(&line)))
        .await
        .unwrap();
    assert!(output[0].starts_with("Checking status for root site owned by "));
    assert_eq!(output[1], "Checking 1 blossom server(s)...");
    let report = &output[2];
    assert!(
        report.contains(&format!("Current Manifest:\n{}", current.id)),
        "{report}"
    );
    assert!(
        report.contains(&format!("older #1 {}", previous.id)),
        "{report}"
    );
    assert!(
        report.contains(&format!("older #2 {}", archived.id)),
        "{report}"
    );
    assert!(report.contains(&format!("▲ {} (2 versions)", primary.url())));
    assert!(report.contains(&format!("▼ {} (1 version)", archive.url())));
    assert!(report.contains("No server hints listed on the current manifest."));
    assert!(report.contains("Files on Additional User Servers:"));
    assert!(report.contains("100% | 1 ok"));
    assert!(report.contains("Manifest hint servers: 0\nAdditional user servers: 1"));
    assert!(report.ends_with("Manifest versions found: 3"));
    assert!(primary.published().is_empty() && archive.published().is_empty());
    relay::close().await;
    shutdown.await;
}

#[test]
fn untrusted_file_tags_cannot_move_the_terminal_cursor() {
    let files = [file("/images/\x1b[2Jname", "a\r\nb", &[])];
    let event = seen("latest", &[], &files).event;
    let report = report::render(&event, &[], &Servers::default(), &files, None, true);
    assert!(!report.contains("\x1b[2J"));
    assert!(ui::strip_ansi(&report).contains("�[2Jname [a��b]"));
}

#[tokio::test]
async fn reports_configuration_and_identity_errors_before_opening_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.json");
    std::fs::write(&path, "{").unwrap();
    let args = Args::parse_from(["status", "--config", path.to_str().unwrap()]).unwrap();
    let error = run(&args).await.unwrap_err().to_string();
    assert!(error.starts_with("Error checking site status: Invalid JSON"));

    let args = Args::parse_from(["status", "--no-config", "--sec", "bad-input"]).unwrap();
    let error = run(&args).await.unwrap_err().to_string();
    assert!(error.starts_with("Error checking site status: Invalid secret format"));
    assert!(!error.contains("bad-input"));
}

#[tokio::test]
async fn failed_history_lookup_preserves_the_transport_diagnostic() {
    let mut messages = Vec::new();
    let mut collect = |line| messages.push(line);
    let result = SiteStatus::from_query(
        Err(anyhow!("history lookup failed")),
        "root site",
        &mut collect,
    )
    .await;
    assert_eq!(result.unwrap_err().to_string(), "history lookup failed");
    let missing = SiteStatus::from_query(Ok((None, vec![])), "root site", &mut collect).await;
    assert_eq!(missing.unwrap_err().downcast_ref::<Exit>().unwrap().0, 1);
    assert_eq!(messages, [ui::red("No manifest event found for root site")]);
}
