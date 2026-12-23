use super::*;

#[test]
fn no_color_marks_the_selected_identity_with_a_text_cursor() {
    let dir = tempdir().unwrap();
    let mut tty = Terminal::no_color(dir.path(), &["browse"]);
    tty.expect(">Enter npub manually");
    tty.send(DOWN);
    tty.expect(">Generate a new private key");
    assert!(!tty.screen().contents().contains(">Enter npub manually"));
    tty.send("q");
    tty.exit(0);
}

#[test]
fn browse_identity_menu_highlights_the_selected_option_and_skips_separators() {
    let dir = tempdir().unwrap();
    let mut tty = Terminal::start(dir.path(), &["browse"]);
    tty.expect_frame(include_str!("frames/identity.txt"));
    tty.expect_selection("Enter npub manually");
    tty.send(DOWN);
    tty.expect_selection("Generate a new private key");
    tty.send(UP);
    tty.expect_selection("Enter npub manually");
    tty.send(ENTER);
    tty.expect("Enter npub:");
    tty.send("invalid\r");
    tty.expect("Invalid npub format");
    tty.send(ESC);
    tty.expect_selection("Enter npub manually");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.expect_selection("Use an existing private key");
    tty.send(ENTER);
    tty.expect("Enter private key (nsec/hex):");
    tty.send("bogus");
    tty.expect("•••••");
    assert!(!tty.screen().contents().contains("bogus"));
    tty.send(ENTER);
    tty.expect("Invalid private key");
    tty.send(ESC);
    tty.expect_selection("Enter npub manually");
    tty.send("q");
    tty.exit(0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_distinguishes_empty_results_from_a_single_site() {
    let relay = relay::Relay::start().await;
    let dir = tempdir().unwrap();
    let key = relay::pubkey();
    let args = ["browse", "--pubkey", &key, "--relays", &relay.url];
    let empty = Terminal::with_relay(dir.path(), &args, &relay.url).exit(0);
    assert!(empty.contains("No sites found for this user."));
    relay.seed(relay::sign(
        15128,
        1_700_000_000,
        json!([["path", "/index.html", "a".repeat(64)]]),
        "",
    ));
    let mut tty = Terminal::with_relay(dir.path(), &args, &relay.url);
    tty.expect_selection("index.html");
    tty.send("q");
    tty.exit(0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_lists_and_filters_signed_files_and_cancels_deletion() {
    let relay = relay::Relay::start().await;
    relay.seed(relay::sign(
        15128,
        1_700_000_000,
        json!([
            ["title", "Field Notes"],
            ["path", "/index.html", "a".repeat(64)],
            ["path", "/style.css", "b".repeat(64)],
        ]),
        "",
    ));
    relay.seed(relay::sign(
        35128,
        1_700_000_001,
        json!([
            ["d", "archive"],
            ["title", "Archive"],
            ["path", "/index.html", "c".repeat(64)]
        ]),
        "",
    ));
    let dir = tempdir().unwrap();
    let mut tty = Terminal::with_relay(
        dir.path(),
        &[
            "browse",
            "--pubkey",
            &relay::pubkey(),
            "--relays",
            &relay.url,
        ],
        &relay.url,
    );
    tty.expect("Select Site to Browse");
    tty.expect_selection("Field Notes");
    tty.send(DOWN);
    tty.expect_selection("Archive");
    tty.send(UP);
    tty.expect_selection("Field Notes");
    tty.send(ENTER);
    tty.expect_selection("index.html");
    tty.send(DOWN);
    tty.expect_selection("style.css");
    tty.send(ENTER);
    tty.expect("File Details");
    tty.expect("Path: /style.css");
    tty.expect("Event JSON:");
    tty.send(ENTER);
    tty.expect_selection("style.css");
    tty.send(" ");
    tty.expect("[1]");
    tty.send("s");
    tty.expect_row(3, "style.css");
    tty.send("s");
    tty.expect_row(3, "index.html");
    tty.send("a");
    tty.send("/");
    tty.expect("Filter: _");
    tty.send("htmlx");
    tty.expect("Filter: htmlx_");
    tty.send(BACKSPACE);
    tty.expect("Filter: html_");
    tty.send(ENTER);
    tty.expect("filtered: html");
    tty.expect_selection("index.html");
    assert!(!tty.screen().contents().contains("style.css"));
    tty.send(BACKSPACE);
    tty.expect("Type 'yes' to confirm");
    tty.send(ESC);
    tty.expect_row(31, "Filtered: html");
    tty.send(ESC);
    tty.expect("style.css");
    tty.send(BACKSPACE);
    tty.expect("Type 'yes' to confirm");
    tty.send("yes");
    tty.expect("Authentication required for deletion");
    tty.send("2");
    tty.expect("Enter nsec:");
    tty.send("invalid");
    tty.expect("[•••••••]");
    tty.send(ENTER);
    tty.expect("Authentication failed");
    tty.send(ESC);
    tty.expect("Authentication cancelled");
    tty.send("q");
    tty.expect("Select Site to Browse");
    tty.send("q");
    tty.exit(0);
    assert!(relay.state.lock().unwrap().published.is_empty());
}

#[test]
fn browse_reports_invalid_credentials_and_no_relays_before_entering_the_browser() {
    let dir = tempdir().unwrap();
    let no_relay = Terminal::start(dir.path(), &["browse", "--pubkey", &relay::pubkey()]).exit(1);
    assert!(no_relay.contains("No relays configured and fallbacks disabled."));
    let invalid = Terminal::start(dir.path(), &["browse", "--sec", "broken"]).exit(1);
    assert!(
        invalid
            .contains("[ERROR] error-utils: Error in browse mode: Invalid secret format in --sec.")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_requires_a_second_confirmation_after_authentication_and_verifies_local_deletion() {
    let relay = relay::Relay::start().await;
    let manifest = relay::sign(
        15128,
        1_700_000_000,
        json!([["path", "/index.html", "a".repeat(64)]]),
        "",
    );
    let id = manifest["id"].as_str().unwrap().to_owned();
    relay.seed(manifest);
    let dir = tempdir().unwrap();
    let mut tty = Terminal::with_relay(
        dir.path(),
        &[
            "browse",
            "--pubkey",
            &relay::pubkey(),
            "--relays",
            &relay.url,
        ],
        &relay.url,
    );
    tty.expect_selection("index.html");
    tty.send(BACKSPACE);
    tty.expect("Type 'yes' to confirm");
    tty.send("yes");
    tty.expect("Authentication required for deletion");
    tty.send("1");
    tty.expect("Enter hex private key:");
    tty.send(relay::SEC);
    tty.send(ENTER);
    tty.expect("Type 'yes' to confirm");
    assert!(relay.state.lock().unwrap().published.is_empty());
    tty.send("yes");
    tty.expect("Deleted 1 file. Verifying...");
    tty.expect("Verified: 1 removed");
    assert!(!tty.screen().contents().contains("index.html"));
    tty.expect("Ready");
    tty.send("q");
    tty.exit(0);
    let data = relay.state.lock().unwrap();
    assert_eq!(data.published.len(), 1);
    let event = &data.published[0];
    assert_eq!(event["kind"], 5);
    assert_eq!(event["pubkey"], relay::pubkey());
    assert!(
        event["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tag| tag[0] == "e" && tag[1] == id)
    );
    assert!(!data.events.iter().any(|event| event.id.to_hex() == id));
}
