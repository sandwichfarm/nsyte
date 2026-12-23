use super::*;
use nostr::{Keys, ToBech32};

#[tokio::test]
async fn list_trusts_one_round_of_hints_and_filters_the_current_file_tree() {
    let p = Project::new().await;
    let newer = Relay::start().await;
    let untrusted = Relay::start().await;
    p.relay
        .seed(sign(0, CREATED, json!([]), r#"{"name":"Field Reporter"}"#));
    p.relay.seed(sign(
        35128,
        CREATED,
        json!([
            ["d", "docs"],
            ["path", "/old.html", hash(PAGE)],
            ["relay", newer.url]
        ]),
        "",
    ));
    newer.seed(sign(
        35128,
        CREATED + 1,
        json!([
            ["d", "docs"],
            ["path", "/index.html", hash(PAGE)],
            ["path", "/img/logo.png", hash(ASSET)],
            ["path", "/img/logo.png.map", hash(ASSET)],
            ["path", "/img/logo.pngx", hash(ASSET)],
            ["relay", untrusted.url]
        ]),
        "",
    ));
    untrusted.seed(sign(
        35128,
        CREATED + 2,
        json!([["d", "docs"], ["path", "/untrusted.html", hash(PAGE)]]),
        "",
    ));
    let tree = p.ok(&["ls", "/img", "-p", &pubkey(), "-d", "docs"]).await;
    contains(
        &tree,
        &[
            "Listing files for named site \"docs\"",
            "Field Reporter",
            "Filtering by path: img/",
            "img/",
            "logo.png",
            "logo.png.map",
            "logo.pngx",
            "Total files: 3",
        ],
    );
    assert!(!tree.contains("index.html") && !tree.contains("old.html"));
    let file = p
        .ok(&["list", "img/logo.png", "--sec", SEC, "--name", "docs"])
        .await;
    contains(&file, &["logo.png", "logo.png.map", "Total files: 2"]);
    assert!(!file.contains("logo.pngx"));
    let missing = p
        .ok(&["list", "absent", "-p", &pubkey(), "-d", "docs"])
        .await;
    contains(&missing, &["No files found matching path: absent/"]);
    assert!(untrusted.state.lock().unwrap().frames.is_empty());
    assert!(p.server.state.lock().unwrap().requests.is_empty());
}

#[tokio::test]
async fn sites_falls_back_to_paged_requests_and_displays_only_the_latest_revision() {
    let p = Project::new().await;
    p.seed_site(None);
    for index in 1..=105 {
        p.relay.seed(sign(
            35128,
            CREATED + index,
            json!([
                ["d", format!("site-{index}")],
                ["path", "/index.html", hash(PAGE)]
            ]),
            "",
        ));
    }
    let current = sign(
        35128,
        CREATED + 106,
        json!([
            ["d", "site-1"],
            ["title", "Current revision"],
            ["description", "x".repeat(90)]
        ]),
        "",
    );
    p.relay.seed(current.clone());
    let mut invalid = sign(35128, CREATED + 107, json!([["d", "forged"]]), "");
    invalid["content"] = json!("invalid signature");
    p.relay.seed(invalid);
    let output = p.ok(&["sites", "--pubkey", &pubkey()]).await;
    contains(
        &output,
        &[
            "Found 106 site(s):",
            "Current revision",
            current["id"].as_str().unwrap(),
            &format!("{}...", "x".repeat(57)),
            "NAMED:site-105",
            "ROOT",
            "Untitled",
            "No description",
        ],
    );
    assert_eq!(output.matches("Event ID:").count(), 106);
    assert!(!output.contains("forged"));
    assert!(output.find("Current revision").unwrap() < output.find("NAMED:site-105").unwrap());
    assert!(output.find("NAMED:site-105").unwrap() < output.find("ROOT").unwrap());
    let state = p.relay.state.lock().unwrap();
    assert!(state.frames.iter().any(|frame| frame[0] == "NEG-OPEN"));
    assert!(
        state
            .frames
            .iter()
            .any(|frame| frame[0] == "REQ" && frame[2]["until"].is_number())
    );
    assert!(state.published.is_empty());
}

#[tokio::test]
async fn status_merges_versions_across_relays_and_separates_additional_user_servers() {
    let p = Project::new().await;
    let mirror = Relay::start().await;
    let other_server = Blossom::start().await;
    other_server.seed(ASSET);
    p.configure(json!({"id":"docs"}));
    p.relay.seed(sign(
        10063,
        CREATED,
        json!([["server", p.server.url], ["server", other_server.url]]),
        "",
    ));
    let previous = sign(
        35128,
        CREATED,
        json!([
            ["d", "docs"],
            ["path", "/older.html", hash(PAGE)],
            ["relay", mirror.url]
        ]),
        "",
    );
    p.relay.seed(previous.clone());
    mirror.seed(previous);
    mirror.seed(sign(
        35128,
        CREATED + 1,
        json!([
            ["d", "docs"],
            ["path", "/index.html", p.server.seed(PAGE)],
            ["path", "/assets/picture.bin", p.server.seed(ASSET)],
            ["server", p.server.url]
        ]),
        "",
    ));
    let summary = p.ok(&["status", "-p", &pubkey()]).await;
    contains(
        &summary,
        &[
            "Checking status for named site \"docs\"",
            "Current Manifest:",
            "Manifest Relay Coverage:",
            "Additional User Blossom Servers:",
            "Files on Manifest Hint Servers:",
            "Files on Additional User Servers:",
            "Use --full to show the full file list.",
            "Manifest versions found on 2 relay(s)",
            "Manifest versions found: 2",
            "Files available on 2 checked server(s)",
            "Manifest hint servers: 1",
            "Additional user servers: 1",
            "older #1",
            "Total files: 2",
        ],
    );
    assert_eq!(p.server.calls(Method::HEAD).len(), 2);
    assert_eq!(other_server.calls(Method::HEAD).len(), 2);
    let full = p.ok(&["status", "assets", "--full", "--sec", SEC]).await;
    contains(
        &full,
        &[
            "Filtering by path: assets/",
            "Files:",
            "assets/",
            "picture.bin",
            "Total files: 1",
        ],
    );
    assert!(!full.contains("index.html"));
    let missing = p.ok(&["status", "nothing", "--sec", SEC]).await;
    contains(
        &missing,
        &["No files found matching path: nothing/", "Total files: 0"],
    );
}

#[tokio::test]
async fn empty_relays_distinguish_absent_sites_from_a_failed_lookup() {
    let p = Project::new().await;
    let owner = pubkey();
    contains(
        &p.ok(&["sites", "-p", &owner]).await,
        &["No sites found for this pubkey."],
    );
    for (args, message) in [
        (
            vec!["list", "-p", &owner],
            "No manifest event found for root site",
        ),
        (
            vec!["status", "-p", &owner],
            "No manifest event found for root site",
        ),
        (
            vec!["get", "index.html", "-p", &owner],
            "No manifest found for root site.",
        ),
        (
            vec!["put", "file", "/", "--sec", SEC],
            "No existing manifest found for root site.",
        ),
        (
            vec!["download", "-p", &owner, "-d", "docs"],
            "No files found for named site \"docs\".",
        ),
        (
            vec!["snapshot", "--sec", SEC],
            "No manifest found for root site.",
        ),
        (
            vec!["delete", "--sec", SEC, "-y"],
            "No root site manifest event found.",
        ),
        (
            vec!["delete", "--sec", SEC, "-y", "-d", "docs"],
            "No manifest event found for named site \"docs\"",
        ),
        (
            vec!["undeploy", "--sec", SEC, "-y"],
            "No manifest event found for root site.",
        ),
    ] {
        contains(&p.error(&args).await, &[message]);
    }
    let npub = Keys::parse(SEC).unwrap().public_key().to_bech32().unwrap();
    let debug = p
        .error(&["debug", &npub, "--show-events", "--relays", &p.relay.url])
        .await;
    contains(
        &debug,
        &[
            "Critical Issues:",
            "No relay list found",
            "Warnings:",
            "No profile found",
            "Debug complete.",
        ],
    );
    assert!(p.published().is_empty());
    assert!(p.server.calls(Method::PUT).is_empty());
    assert!(p.server.calls(Method::DELETE).is_empty());
}

#[tokio::test]
async fn explicit_fallback_is_required_when_no_project_relays_are_configured() {
    let p = Project::new().await;
    p.configure(json!({"relays":[]}));
    p.seed_site(None);
    for command in ["list", "sites", "snapshot", "status"] {
        let args = [command, "--sec", SEC];
        contains(
            &p.error(&args).await,
            &["No relays configured and fallbacks disabled."],
        );
        let mut fallback = args.to_vec();
        fallback.push("--use-fallback-relays");
        let output = p.ok(&fallback).await;
        contains(&output, &[&p.relay.url]);
    }
    assert_eq!(p.published().len(), 1);
    assert_eq!(p.last_event(5128)["pubkey"], pubkey());
}
