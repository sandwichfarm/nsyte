use super::*;

#[test]
fn init_named_site_validates_input_and_saves_only_public_settings() {
    let dir = tempdir().unwrap();
    let mut tty = Terminal::start(dir.path(), &["init"]);
    tty.expect_frame(include_str!("frames/init.txt"));
    enter_test_key(&mut tty);
    tty.expect("Named site");
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("Enter site identifier");
    tty.send("roadbook\r");
    tty.expect("Enter site title");
    tty.send("Field Notes\r");
    tty.expect("Enter site description");
    tty.send("Trail reports\r");
    tty.expect("Enter relay URL");
    tty.expect("wss://relay.damus.io");
    tty.resize(32, 24);
    tty.expect("wss://nostr.cercatr...");
    tty.resize(32, 132);
    tty.expect("wss://nostr.cercatrova.me");
    tty.send("relay.example.org\r\r");
    // The section heading also starts with "Enter blossom server URL".
    // Wait for the prompt itself, after raw mode has been enabled.
    tty.expect("Enter blossom server URL:");
    tty.send_unbuffered("missing-scheme\r");
    tty.expect("Invalid URL format");
    tty.send_unbuffered("https://blossom.example.org\r\r");
    let summary = tty.exit(0);
    assert!(summary.contains("Project initialized successfully"));
    assert!(summary.contains("Site: roadbook"));
    assert!(summary.contains("Authentication: private key"));
    let config = read_json(&dir.path().join(CONFIG));
    assert_eq!(config["id"], "roadbook");
    assert_eq!(config["title"], "Field Notes");
    assert_eq!(config["description"], "Trail reports");
    assert_eq!(config["relays"], json!(["wss://relay.example.org/"]));
    assert_eq!(config["servers"], json!(["https://blossom.example.org"]));
    assert!(!config.to_string().contains(relay::SEC));
}

#[test]
fn init_overwrites_invalid_configuration_only_after_confirmation() {
    let dir = project(json!({"relays": "invalid"}));
    let path = dir.path().join(CONFIG);
    let initial = fs::read(&path).unwrap();
    let mut tty = Terminal::start(dir.path(), &["init"]);
    tty.expect("reinitialize the configuration");
    tty.send(ENTER);
    assert!(tty.exit(1).contains("Initialization cancelled"));
    assert_eq!(fs::read(&path).unwrap(), initial);

    fs::write(&path, "{").unwrap();
    let mut tty = Terminal::start(dir.path(), &["init"]);
    tty.expect("reinitialize the configuration");
    tty.send("y\r");
    enter_test_key(&mut tty);
    tty.expect("Root site");
    tty.send(ENTER);
    for prompt in [
        "Enter site title",
        "Enter site description",
        "Enter relay URL",
        "Enter blossom server URL:",
    ] {
        tty.expect(prompt);
        tty.send(ENTER);
    }
    let summary = tty.exit(0);
    assert!(summary.contains("Project reinitialized successfully"));
    assert!(summary.contains("Site: root"));
    let config = read_json(&path);
    assert_eq!(config["relays"], json!([]));
    assert_eq!(config["servers"], json!([]));
    assert!(config["id"].is_null());
}

#[test]
fn init_generates_an_ephemeral_key_and_completes_suggested_urls() {
    let dir = tempdir().unwrap();
    let mut tty = Terminal::start(dir.path(), &["init"]).private();
    tty.expect("Generate a new private key");
    tty.send(ENTER);
    tty.expect("Generated new private key:");
    tty.expect("Save this key securely");
    tty.expect("Root site");
    tty.send(ENTER);
    for prompt in ["Enter site title", "Enter site description"] {
        tty.expect(prompt);
        tty.send(ENTER);
    }
    for (prompt, prefix, suggestion) in [
        ("Enter relay URL", "wss://relay.p", "wss://relay.primal.net"),
        (
            "Enter blossom server URL:",
            "https://cdn.s",
            "https://cdn.sovbit.host",
        ),
    ] {
        tty.expect(prompt);
        tty.send(prefix);
        tty.send(DOWN);
        tty.expect(suggestion);
        tty.send("\r\r");
    }
    assert!(tty.exit(0).contains("Project initialized successfully"));
    let config = read_json(&dir.path().join(CONFIG));
    assert!(config["relays"] == json!(["wss://relay.primal.net/"]));
    assert!(config["servers"] == json!(["https://cdn.sovbit.host"]));
    assert!(config.get("bunkerPubkey").is_none());
    assert!(
        !regex::Regex::new("[[:xdigit:]]{64}")
            .unwrap()
            .is_match(&config.to_string())
    );
}

#[test]
fn config_editor_cancels_resets_saves_and_discards_unsaved_changes() {
    let dir = project(json!({"title":"Trail", "relays":[], "servers":[]}));
    let path = dir.path().join(CONFIG);
    let mut tty = Terminal::start(dir.path(), &["config", "--path", CONFIG]);
    tty.expect("Configuration loaded");
    tty.expect("nsyte config");
    assert!(tty.screen().alternate_screen());
    // Complete a key-driven redraw so the event reader is listening for resize.
    tty.send("h");
    tty.expect_row(29, "Hide help • q Quit");
    tty.resize(24, 92);
    tty.expect_row(21, "Hide help • q Quit");
    tty.resize(32, 132);
    tty.expect_row(29, "Hide help • q Quit");
    tty.send("s");
    tty.expect("No changes to save");
    tty.send(ENTER);
    tty.expect("Editing title");
    tty.send("X");
    tty.expect("TrailX_");
    tty.expect_line_ending("TrailX");
    tty.send(ESC);
    tty.expect("Edit cancelled");
    tty.send("\r test\r");
    tty.expect("Unsaved changes");
    tty.send("r");
    tty.expect("Configuration reset to original");
    assert!(!tty.screen().contents().contains("Trail test"));
    tty.send("\r Notes!\x7f\r");
    tty.expect("Value updated");
    tty.send("s");
    tty.expect("Configuration saved successfully");
    assert_eq!(read_json(&path)["title"], "Trail Notes");
    tty.send("\r uncommitted\r");
    tty.expect("Unsaved changes");
    tty.send("q");
    tty.expect("Save before exiting?");
    tty.send("n\r");
    tty.exit(0);
    assert_eq!(read_json(&path)["title"], "Trail Notes");
}

#[test]
fn config_editor_adds_normalizes_and_removes_relay_entries() {
    let dir = project(json!({"relays": ["wss://old.example.org"], "servers":[]}));
    let mut tty = Terminal::start(dir.path(), &["config"]);
    tty.expect("Configuration loaded");
    tty.send(ENTER);
    tty.expect("Array expanded");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("Enter relay URL");
    tty.send("wss://\r");
    tty.expect("Invalid relay URL");
    tty.send_unbuffered("new.example.org\r");
    tty.expect("Item added");
    tty.expect("wss://new.example.org");
    tty.send(UP);
    tty.send(BACKSPACE);
    tty.expect("Delete \"wss://old.example.org\"");
    tty.send("maybe\r");
    tty.expect("Invalid answer.");
    tty.send_unbuffered("n\r");
    tty.expect("▶   relays[0]");
    tty.expect("wss://old.example.org");
    tty.expect("wss://new.example.org/");
    tty.send(BACKSPACE);
    tty.expect("Delete \"wss://old.example.org\"");
    tty.send("y\r");
    tty.expect("Item deleted");
    tty.send(ESC);
    tty.expect("All sections collapsed");
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("Array expanded");
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("Enter new value:");
    tty.send("https://blossom.example.org\r");
    tty.expect("Item added");
    tty.send("q");
    tty.expect("Save before exiting?");
    tty.send(ENTER);
    tty.expect("Configuration saved successfully");
    tty.exit(0);
    assert_eq!(
        read_json(&dir.path().join(CONFIG))["relays"],
        json!(["wss://new.example.org/"])
    );
    assert_eq!(
        read_json(&dir.path().join(CONFIG))["servers"],
        json!(["https://blossom.example.org"])
    );
}

#[test]
fn config_editor_validates_profile_properties_and_refuses_an_invalid_save_on_exit() {
    let dir = project(json!({"profile": {}, "relays":[], "servers":[]}));
    let path = dir.path().join(CONFIG);
    let initial = fs::read(&path).unwrap();
    let mut tty = Terminal::start(dir.path(), &["config"]);
    tty.expect("Configuration loaded");
    tty.send(ENTER);
    tty.expect("Object expanded");
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("Enter property name:");
    tty.send("bad.name\r");
    tty.expect("Invalid property name");
    tty.send_unbuffered("nip05\r");
    tty.expect("Enter value for nip05:");
    tty.send("missing-domain\r");
    tty.expect("Property added");
    tty.send("q");
    tty.expect("Save before exiting? (Y/n)");
    tty.send(ENTER);
    tty.expect("Validation failed");
    assert_eq!(fs::read(&path).unwrap(), initial);
    tty.send(BACKSPACE);
    tty.expect("Delete \"missing-domain\"");
    tty.send("y\r");
    tty.expect("Property deleted");
    tty.send(ENTER);
    // Earlier answers remain on the primary screen. Wait for the empty
    // prompt, then submit an empty name and its correction in one burst.
    tty.expect_line_ending("Enter property name: ›");
    tty.send("\rname\r");
    tty.expect("Enter value for name:");
    assert!(tty.screen().contents().contains("Invalid property name"));
    tty.send("Field Notes\r");
    tty.expect("Property added");
    tty.send("s");
    tty.expect("Configuration saved successfully");
    tty.send("q");
    tty.exit(0);
    assert_eq!(read_json(&path)["profile"], json!({"name":"Field Notes"}));
}

#[test]
fn config_editor_accepts_only_a_valid_manual_bunker_identity() {
    let dir = project(json!({"bunkerPubkey":"22".repeat(32), "relays":[], "servers":[]}));
    let mut tty = Terminal::start(dir.path(), &["config"]);
    tty.expect("Configuration loaded");
    tty.send(ENTER);
    tty.expect_selection("Enter npub manually");
    tty.send(ESC);
    tty.expect("Bunker selection cancelled");
    tty.send(ENTER);
    tty.expect_selection("Enter npub manually");
    tty.send(ENTER);
    tty.expect("Enter npub:");
    tty.send("not-an-npub\r");
    tty.expect("Invalid npub format");
    tty.send_unbuffered(ESC);
    tty.expect_selection("Enter npub manually");
    tty.send(ENTER);
    tty.expect("Enter npub:");
    tty.send(&nsyte::resolve::npub(&relay::pubkey()).unwrap());
    tty.send(ENTER);
    tty.expect("Bunker pubkey updated");
    tty.send("s");
    tty.expect("Configuration saved successfully");
    tty.send("q");
    tty.exit(0);
    assert_eq!(
        read_json(&dir.path().join(CONFIG))["bunkerPubkey"],
        relay::pubkey()
    );
}

#[test]
fn config_editor_matches_the_reference_view_of_expanded_relays() {
    let dir = project(json!({
        "title":"Field Notes",
        "description":"A journal of trails, weather and fieldwork.",
        "relays":["wss://relay.example.org/", "wss://mirror.example.org/"],
        "servers":["https://blossom.example.org/"],
        "gatewayHostnames":["nsite.lol"],
        "fallback":"index.html",
        "publishRelayList":true,
        "publishServerList":true,
        "publishProfile":true,
        "profile":{"name":"Field Notes","about":"A seasonal journal."}
    }));
    let mut tty = Terminal::start(dir.path(), &["config", "--path", CONFIG]);
    tty.expect("Configuration loaded");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect_frame(include_str!("frames/config.txt"));
    tty.send("q");
    tty.exit(0);
}

#[test]
fn config_editor_sets_a_fallback_without_changing_the_root_site() {
    let dir = project(json!({"relays":[], "servers":[], "id":null, "fallback":""}));
    let mut tty = Terminal::start(dir.path(), &["config"]);
    tty.expect("Configuration loaded");
    tty.send(DOWN);
    tty.send(DOWN);
    tty.expect("▶ id");
    tty.send(DOWN);
    tty.expect("Fallback path for 404 errors");
    tty.send(ENTER);
    tty.expect("Editing fallback");
    tty.send("404.html\r");
    tty.expect("Value updated");
    tty.send("s");
    tty.expect("Configuration saved successfully");
    tty.send("q");
    tty.exit(0);
    let config = read_json(&dir.path().join(CONFIG));
    assert_eq!(config["fallback"], "404.html");
    assert_eq!(config.get("id"), Some(&Value::Null));
}

#[test]
fn init_reports_an_unreadable_custom_path_without_modifying_the_project() {
    let dir = project(json!({"relays":[], "servers":[]}));
    let path = dir.path().join(CONFIG);
    let initial = fs::read(&path).unwrap();
    let tty = Terminal::start(dir.path(), &["init", "--config", ".nsite"]);
    let output = tty.exit(1);
    assert!(output.contains("Error initializing project: Failed to read project file: .nsite"));
    assert_eq!(fs::read(path).unwrap(), initial);
}
