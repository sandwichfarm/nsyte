use super::*;

#[test]
fn prompted_secret_is_hidden_and_mismatch_defaults_to_abort() {
    let dir = project(json!({
        "bunkerPubkey": "22".repeat(32),
        "relays":["ws://127.0.0.1:1"],
        "servers":[BLOSSOM]
    }));
    let mut tty = Terminal::start(
        dir.path(),
        &[
            "deploy",
            ".",
            "--dry-run",
            "--dry-run-output",
            "preview",
            "--prompt-sec",
        ],
    );
    tty.expect("Enter your nsec or nbunksec:");
    tty.send_unbuffered(relay::SEC);
    tty.expect(&"*".repeat(relay::SEC.len()));
    tty.send(ENTER);
    tty.expect("Continue anyway? (y/N)");
    assert!(
        tty.screen()
            .contents()
            .contains("This might be the wrong key")
    );
    assert!(!tty.screen().contents().contains(relay::SEC));
    tty.send(ENTER);
    assert!(tty.exit(1).contains("Aborted."));
    assert!(!dir.path().join("preview").exists());
}

#[test]
fn cancel_bunker_connection_and_ci_before_contacting_a_signer() {
    let dir = tempdir().unwrap();
    for (args, choice, prompt) in [
        (vec!["bunker", "connect"], DOWN, "Enter the bunker URL"),
        (vec!["ci"], "", "Enter relays (comma-separated)"),
    ] {
        let mut tty = Terminal::start(dir.path(), &args);
        tty.expect("How would you like to connect to the bunker?");
        tty.send(choice);
        tty.send(ENTER);
        tty.expect(prompt);
        tty.send(CTRL_C);
        tty.exit(130);
    }
    assert!(!dir.path().join(CONFIG).exists());
}

#[test]
fn import_bunker_privately_then_select_it_and_decline_removal() {
    let dir = project(json!({"relays":[], "servers":[]}));
    let account = relay::pubkey();
    let credential = nsyte::auth::encode_nbunksec(&nsyte::auth::BunkerInfo {
        pubkey: account.clone(),
        local_key: "44".repeat(32),
        secret: None,
        relays: vec!["ws://127.0.0.1:1".to_owned()],
    })
    .unwrap();
    let mut tty = Terminal::start(dir.path(), &["bunker", "import"]).private();
    tty.expect("Enter the nbunksec string to import:");
    tty.send("invalid\r");
    tty.expect("Invalid nbunksec string");
    tty.expect_line_ending("›");
    let (prefix, rest) = credential.split_at(12);
    tty.send_unbuffered(prefix);
    tty.expect("************");
    assert!(!tty.screen().contents().contains(prefix));
    tty.send(rest);
    tty.send(ENTER);
    tty.expect("Would you like to use this bunker for the current project?");
    assert!(!tty.screen().contents().contains(&credential));
    tty.send("n\r");
    assert!(tty.exit(0).contains("Successfully imported bunker"));
    let path = dir.path().join(CONFIG);
    assert!(read_json(&path).get("bunkerPubkey").is_none());

    let mut tty = Terminal::start(dir.path(), &["bunker", "use"]);
    tty.expect("Select a bunker to use for this project:");
    tty.send(ENTER);
    assert!(tty.exit(0).contains("Project configured to use bunker"));
    assert_eq!(read_json(&path)["bunkerPubkey"], account);

    let mut tty = Terminal::start(dir.path(), &["bunker", "remove"]);
    tty.expect("Select a bunker to remove:");
    tty.send(ENTER);
    tty.expect("Are you sure you want to remove bunker");
    tty.send(ENTER);
    assert!(tty.exit(0).contains("Operation cancelled."));
    assert_eq!(read_json(&path)["bunkerPubkey"], account);
}
