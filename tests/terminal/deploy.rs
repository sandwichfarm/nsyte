use super::*;

#[test]
fn scan_can_expand_skip_or_interrupt_collapsed_findings() {
    let dir = tempdir().unwrap();
    let lines = (0..14)
        .map(|i| format!("API_KEY=example-{i}\n"))
        .collect::<String>();
    fs::write(dir.path().join("test.txt"), lines).unwrap();
    for (key, code) in [("e", 1), ("x", 1), (CTRL_C, 130)] {
        let mut tty = Terminal::start(dir.path(), &["scan", "."]);
        tty.expect("any other key: continue");
        tty.expect("14 things to review");
        tty.expect("4 more");
        assert!(!tty.screen().contents().contains("test.txt:14"));
        tty.send_unbuffered(key);
        let output = tty.exit(code);
        assert_eq!(output.contains("test.txt:14"), key == "e");
        assert_eq!(
            output.contains("run with -v to list everything"),
            key == "x"
        );
        assert_eq!(output.contains("14 may be secrets"), key != CTRL_C);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deployment_defaults_to_cancelling_at_the_scan_gate() {
    let relay = relay::Relay::start().await;
    let dir = tempdir().unwrap();
    let site = dir.path().join("public");
    fs::create_dir(&site).unwrap();
    for (finding, prompt) in [
        ("API_KEY=example-123", "Deploy with the items above?"),
        (
            "nbunksec1qqqqqqqqqqqqqqqqqqqqqqqqq",
            "1 likely secret(s) found. Deploy anyway?",
        ),
    ] {
        fs::write(site.join("config.txt"), finding).unwrap();
        let mut tty = Terminal::with_relay(
            dir.path(),
            &[
                "deploy",
                "public",
                "--no-config",
                "--relays",
                &relay.url,
                "--servers",
                BLOSSOM,
                "--sec",
                relay::SEC,
            ],
            &relay.url,
        );
        tty.expect(prompt);
        tty.send(ENTER);
        assert!(tty.exit(1).contains("Deploy cancelled."));
    }
    assert!(relay.state.lock().unwrap().published.is_empty());
}

#[test]
fn interrupted_setup_leaves_a_project_untouched() {
    let dir = tempdir().unwrap();
    let mut tty = Terminal::start(dir.path(), &["deploy", ".", "--dry-run"]);
    tty.expect("How would you like to manage your nostr key?");
    tty.send(CTRL_C);
    tty.exit(130);
    assert!(!dir.path().join(CONFIG).exists());
}

#[test]
fn deploy_can_cancel_reconnecting_a_missing_bunker() {
    let dir = project(json!({
        "bunkerPubkey":relay::pubkey(), "relays":["ws://127.0.0.1:1"], "servers":[BLOSSOM]
    }));
    let original = fs::read(dir.path().join(CONFIG)).unwrap();
    for (choice, question, invalid, error) in [
        (
            "",
            "Enter relays (comma-separated)",
            "wss://",
            "Invalid relay URL",
        ),
        (
            DOWN,
            "Enter the bunker URL",
            "invalid",
            "Bunker URL must start with bunker://",
        ),
    ] {
        let mut tty = Terminal::start(dir.path(), &["deploy", "."]);
        tty.expect("How would you like to reconnect");
        tty.send(choice);
        tty.send(ENTER);
        tty.expect(question);
        tty.send(&format!("{invalid}\r"));
        tty.expect(error);
        // Wait for the retry prompt to re-enter raw mode before Ctrl-C.
        tty.expect_line_ending("›");
        tty.send_unbuffered(CTRL_C);
        tty.exit(130);
    }
    let mut tty = Terminal::start(dir.path(), &["deploy", "."]);
    tty.expect("How would you like to reconnect");
    tty.expect("Cancel");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.send(ENTER);
    assert!(tty.exit(1).contains("Failed to reconnect to bunker"));
    assert_eq!(fs::read(dir.path().join(CONFIG)).unwrap(), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_deployment_can_cancel_instead_of_resyncing() {
    use sha2::{Digest, Sha256};

    let relay = relay::Relay::start().await;
    let contents = "<h1>Field Notes</h1>";
    let hash = format!("{:x}", Sha256::digest(contents));
    relay.seed(relay::sign(
        15128,
        1_700_000_000,
        json!([["title", "Field Notes"], ["path", "/index.html", hash],]),
        "",
    ));
    let dir = project(json!({"relays":[relay.url], "servers":[BLOSSOM]}));
    fs::create_dir(dir.path().join("public")).unwrap();
    fs::write(dir.path().join("public/index.html"), contents).unwrap();
    let mut tty = Terminal::with_relay(dir.path(), &["deploy", "public"], &relay.url);
    enter_test_key(&mut tty);
    tty.expect("No new files detected");
    tty.expect("Force re-upload everything");
    tty.expect("Cancel");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.send(ENTER);
    tty.exit(0);
    assert!(relay.state.lock().unwrap().published.is_empty());

    // A verbose terminal displays the sync guidance without the interactive
    // menu, even when signing still requires the key setup prompt.
    let mut existing = read_json(&dir.path().join(CONFIG));
    existing["gatewayHostnames"] = json!(["sites.example.org"]);
    fs::write(dir.path().join(CONFIG), existing.to_string()).unwrap();
    let mut verbose =
        Terminal::with_relay(dir.path(), &["deploy", "public", "--verbose"], &relay.url);
    enter_test_key(&mut verbose);
    let output = verbose.exit(1);
    assert!(output.contains("No new files to upload. Use --sync"));
    assert!(!output.contains("No new files detected"));
    assert_eq!(read_json(&dir.path().join(CONFIG)), existing);
    assert!(relay.state.lock().unwrap().published.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declining_site_removal_never_publishes_a_deletion() {
    let relay = relay::Relay::start().await;
    relay.seed(relay::sign(
        15128,
        1_700_000_000,
        json!([["path", "/index.html", "a".repeat(64)]]),
        "",
    ));
    relay.seed(relay::sign(
        35128,
        1_700_000_001,
        json!([["d", "blog"], ["path", "/index.html", "b".repeat(64)]]),
        "",
    ));
    let project = project(json!({"relays":[relay.url], "servers":[]}));
    for (args, prompt, answer, expected) in [
        (
            vec!["delete", "--sec", relay::SEC],
            "Are you sure you want to delete the root site? This cannot be undone. (y/N)",
            "n\r",
            "Delete cancelled.",
        ),
        (
            vec!["undeploy", "--sec", relay::SEC],
            "Type \"undeploy\" to confirm",
            "no\r",
            "Undeploy cancelled.",
        ),
        (
            vec!["undeploy", "--name", "blog", "--sec", relay::SEC],
            "Type \"blog\" to confirm",
            "another-site\r",
            "Undeploy cancelled.",
        ),
    ] {
        let mut tty = Terminal::with_relay(project.path(), &args, &relay.url);
        tty.expect(prompt);
        tty.send(answer);
        assert!(tty.exit(0).contains(expected));
    }
    assert!(relay.state.lock().unwrap().published.is_empty());
}
