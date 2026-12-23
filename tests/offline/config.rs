//! Configuration validation, diagnostics and startup backup behavior.
use super::{MINIMAL, PROJECT, Project};
use serde_json::json;
use std::fs;

#[test]
fn validation_summarizes_default_and_custom_project_files() {
    let project = Project::site();
    let path = project.root().join(".nsite/config.json");
    assert_eq!(
        project.run(&["validate"], 0, ""),
        format!(
            "Validating configuration: {}

✓ Configuration is valid!

Configuration Summary:
  Relays: 2
  Servers: 2
  Title: Café & Co.
  Description: A \"small\" site
  App Handler: Enabled (2 kinds)

Tips:
",
            path.display()
        )
    );
    project.write("good.json", MINIMAL);
    assert_eq!(
        project.run(&["val", "--file", "good.json"], 0, ""),
        "Validating configuration: good.json

✓ Configuration is valid!

Configuration Summary:
  Relays: 1
  Servers: 1

Tips:
  - Consider adding 'appHandler' for better discoverability
"
    );
    assert_eq!(
        project.run(
            &["validate", "-f", "missing.json"],
            1,
            "Configuration file not found: missing.json\n"
        ),
        "\nTip: Run 'nsyte init' to create a configuration file.\n"
    );
}

#[test]
fn invalid_project_fields_report_each_error_but_deduplicate_suggestions() {
    let project = Project::new();
    project.write(
        "bad.json",
        json!({
            "bunkerPubkey": "invalid",
            "relays": ["https://localhost", "https://localhost"],
            "servers": ["wss://localhost"],
            "unknown": 0,
            "publishAppHandler": true,
            "appHandler": {"kinds": [-1, 65536]}
        })
        .to_string(),
    );
    let errors = r#"✗ Configuration is invalid!

Errors:
  - /: must NOT have additional properties
  - /bunkerPubkey: must match pattern "^[0-9a-fA-F]{64}$"
  - /relays/0: must match pattern "^wss?://"
  - /relays/1: must match pattern "^wss?://"
  - /relays: must NOT have duplicate items (items ## 1 and 0 are identical)
  - /servers/0: must match pattern "^https?://"
  - /appHandler/kinds/0: must be >= 0
  - /appHandler/kinds/1: must be <= 65535
  - /appHandler/id: is required for root sites (sites without an 'id' field). Root sites must specify 'appHandler.id' to publish app handlers.
"#;
    assert_eq!(
        project.run(&["validate", "-f", "bad.json"], 1, errors),
        "Validating configuration: bad.json


Suggestions:
  - Bunker public key must be a 64-character hex string
  - Relay URLs must start with 'wss://' or 'ws://'
  - Server URLs must start with 'https://' or 'http://'
  - Event kinds must be between 0 and 65535

For schema reference, run: nsyte validate --schema
"
    );
}

#[test]
fn validation_reports_required_fields_and_named_site_metadata_rules() {
    let project = Project::new();
    project.write("bad.json", "{}");
    assert_eq!(
        project.run(
            &["val", "-f", "bad.json"],
            1,
            "✗ Configuration is invalid!

Errors:
  - /: must have required property 'relays'
  - /: must have required property 'servers'
"
        ),
        "Validating configuration: bad.json


Suggestions:
  - Add at least one relay URL to the 'relays' array
  - Add at least one Blossom server URL to the 'servers' array

For schema reference, run: nsyte validate --schema
"
    );
    project.write(
        "bad.json",
        json!({
            "relays": ["ws://127.0.0.1:3101"],
            "servers": ["http://127.0.0.1:3201"],
            "id": "named",
            "publishProfile": true,
            "publishServerList": true
        })
        .to_string(),
    );
    let errors = "✗ Configuration is invalid!

Errors:
  - /publishProfile: Publishing profile, relay list, and server list is only allowed for root sites. Named sites cannot override user-level metadata. Remove publishProfile, publishServerList from your config or set 'id' to null/empty string to make this a root site.
  - /profile: is required when 'publishProfile' is true. Add a 'profile' object with at least one field (name, about, picture, etc.).
";
    assert_eq!(
        project.run(&["validate", "--file", "bad.json"], 1, errors),
        "Validating configuration: bad.json\n\n\nFor schema reference, run: nsyte validate --schema\n"
    );
}

#[test]
fn startup_backs_up_stray_configuration_before_showing_the_schema() {
    let project = Project::site();
    project.write(".nsite/config.txt", "backup me");
    let dir = project.root().join(".nsite");
    let invalid = dir.join("config.txt");
    let errors = format!(
        "
⚠️  Found invalid config files in .nsite directory:
  - {}

nsyte uses config.json for configuration, not YAML or other formats.
",
        invalid.display()
    );
    assert_eq!(
        project.run(&["val", "--schema"], 0, &errors),
        "
✓ Invalid config files have been cleaned up.
Backups were created with .invalid-backup extension.
JSON Schema Location:
  Local: src/schemas/config.schema.json
  URL: https://nsyte.run/schemas/config.schema.json

You can use this schema with VS Code or other editors for auto-completion and validation.
"
    );
    assert!(!invalid.exists());
    assert_eq!(
        fs::read(dir.join("config.txt.invalid-backup")).unwrap(),
        b"backup me"
    );
    assert_eq!(
        fs::read_to_string(dir.join("config.json")).unwrap(),
        PROJECT
    );
}

#[test]
fn malformed_json_reports_the_reference_parser_position() {
    let project = Project::new();
    for (text, location) in [
        (r#"{"relays":[], "servers":[],}"#, "27 (line 1 column 28)"),
        (r#"{"relays": [],"#, "14 (line 1 column 15)"),
        // A multibyte character and a surrogate pair both precede the error.
        ("{\n   \"ä💻\":1,\n }", "15 (line 3 column 2)"),
    ] {
        project.write("bad.json", text);
        let error = format!(
            "Failed to parse JSON:\n  Expected double-quoted property name in JSON at position {location}\n"
        );
        assert_eq!(
            project.run(&["val", "-f", "bad.json"], 1, &error),
            "Validating configuration: bad.json\n\n",
        );
        assert_eq!(
            fs::read_to_string(project.root().join("bad.json")).unwrap(),
            text
        );
    }
}

#[test]
fn config_editor_rejects_redirected_stdio_before_modifying_the_project() {
    let project = Project::site();
    let path = project.root().join(".nsite/config.json");
    let before = fs::read(&path).unwrap();
    let error = "Error in config editor: Config editor requires an interactive terminal";
    let stderr = format!("[ERROR] error-utils: {error}\nError: {error}\n");
    assert_eq!(project.run(&["config"], 1, &stderr), "");
    assert_eq!(fs::read(path).unwrap(), before);
}
