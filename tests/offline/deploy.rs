//! Deployment and announcement dry runs share the unsigned handler fixture.
use super::{MINIMAL, PNG, PROJECT, Project};
use serde_json::{Value, json};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

const BANNER: &str = "
  ┌─────────────────────────────────────────────┐
  │  [DRY RUN] No changes will be made          │
  └─────────────────────────────────────────────┘

";

impl Project {
    #[track_caller]
    fn preview(&self, args: &[&str], case: &str, mut expected_stdout: String) {
        let seconds = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
        };
        let start = seconds();
        let stdout = self.run(args, 0, "");
        let interval = start..=seconds();

        let mut previews: Value = serde_json::from_str(include_str!("previews.json")).unwrap();
        // Both commands must produce the exact same unsigned handler preview.
        if case == "announce" {
            previews[case] =
                json!({"app-handler-31990.json": previews["root"]["app-handler-31990.json"]});
        }
        let events = previews[case].as_object_mut().unwrap();
        let dir = self.root().join("out");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), events.len());
        for (name, event) in events {
            let text = fs::read_to_string(dir.join(name)).unwrap();
            let actual: Value = serde_json::from_str(&text).unwrap();
            // The reference generates each timestamp independently in the
            // dry-run collector. A preview can cross a Unix second boundary.
            let timestamp = actual["created_at"].as_u64().unwrap();
            assert!(
                interval.contains(&timestamp),
                "{name} created_at={timestamp}"
            );
            event["created_at"] = timestamp.into();
            let pretty = format!("{event:#}\n");
            assert_eq!(text, pretty, "preview file {name}");
            expected_stdout = expected_stdout.replace(&format!("@{name}@"), &pretty);
        }
        assert_eq!(stdout, expected_stdout, "stdout of {args:?}");
        assert_eq!(
            fs::read_to_string(self.root().join(".nsite/config.json")).unwrap(),
            PROJECT
        );
    }

    fn scan_lines(&self) -> String {
        let target = self.root().join("site");
        let target = target.display();
        format!("Scanning files in {target}...\n[INFO] files: Scanning local files in {target}\n")
    }
}

// The placeholder is deliberately not a key. Deploy requires --sec in this
// mode but a preview must never try to parse it, fetch an identity or sign.
const PREVIEW: &[&str] = &[
    "site",
    "-i",
    "--dry-run",
    "--dry-run-output",
    "out",
    "--sec",
    "placeholder",
];
const NO_CONFIG: &[&str] = &[
    "--no-config",
    "--relays",
    "ws://127.0.0.1:3101",
    "--servers",
    "http://127.0.0.1:3201",
];

#[test]
fn root_deploy_matches_all_five_drafts_and_prints_only_selected_kinds() {
    let project = Project::site();
    project.write("site/js/app.js", "let a = 1;\n");
    project.write("site/image.png", PNG);
    project.write("site/js/private.js", "omit me\n");
    project.write("site/draft.bak", "discard\n");
    project.write("site/keep.bak", "keep\n");
    project.write("site/.hidden", "private\n");
    project.write("site/.well-known/nostr.json", "{}\n");
    project.write(
        ".nsyte-ignore",
        "# Site exclusions\nsite/*.bak\n!site/keep.bak\nsite/js/private.js\n",
    );
    let cwd = project.root();
    let cwd = cwd.display();
    let scan = project.scan_lines();
    project.preview(
        &[
            &["deploy"],
            PREVIEW,
            &["--dry-run-show-kinds", "10002,unknown,0"],
        ]
        .concat(),
        "root",
        format!(
            "{scan}[INFO] files: Found .nsyte-ignore in {cwd}, loaded 3 custom rules.
[INFO] files: Scan complete: 5 files included, 3 ignored. (Used .nsyte-ignore from CWD)
[INFO] deploy: Found fallback file: /index.html
{BANNER}  File Summary:
    Total local files: 5

  Events that would be published:
    • Site Manifest (kind 15128)
    • App Handler (kind 31990)
    • Profile (kind 0)
    • Relay List (kind 10002)
    • Server List (kind 10063)

  Event previews written to:
    out/
      manifest-15128.json
      app-handler-31990.json
      profile-0.json
      relay-list-10002.json
      server-list-10063.json


── Profile (kind 0) ──

@profile-0.json@
── Relay List (kind 10002) ──

@relay-list-10002.json@"
        ),
    );
}

#[test]
fn named_deploy_ignores_saved_metadata_and_uses_cli_overrides() {
    let project = Project::site();
    let scan = project.scan_lines();
    project.preview(
        &[
            &["dpl"],
            PREVIEW,
            NO_CONFIG,
            &[
                "--name",
                "test-7",
                "--fallback",
                "index.html",
                "--handler-kinds",
                "0,42",
                "--publish-app-handler",
                "--dry-run-show-kinds",
                "35128",
            ],
        ]
        .concat(),
        "named",
        format!(
            "{scan}[INFO] files: Scan complete: 1 files included, 0 ignored.
[INFO] deploy: Found fallback file: /index.html
{BANNER}  File Summary:
    Total local files: 1

  Events that would be published:
    • Site Manifest (kind 35128)
    • App Handler (kind 31990)

  Event previews written to:
    out/
      manifest-35128.json
      app-handler-31990.json


── Site Manifest (kind 35128) ──

@manifest-35128.json@"
        ),
    );
}

#[test]
fn alternate_config_combines_cli_overrides_without_inventing_a_missing_fallback() {
    let project = Project::site();
    let config = json!({
        "relays": ["ws://127.0.0.1:3101"],
        "servers": ["http://127.0.0.1:3201"],
        "id": "second",
        "title": "Other"
    })
    .to_string();
    project.write("other.json", &config);
    let scan = project.scan_lines();
    project.preview(
        &[
            &["--config", "other.json", "deploy"],
            PREVIEW,
            &[
                "--publish-app-handler",
                "--handler-kinds",
                "0x2a,ignored,-5,100000000",
                "--servers",
                "http://127.0.0.1:3101, http://127.0.0.1:3101",
                "--fallback",
                "missing.html",
                "--dry-run-show-kinds",
                "31990",
            ],
        ]
        .concat(),
        "missingFallback",
        format!(
            "{scan}[INFO] files: Scan complete: 1 files included, 0 ignored.
[WARN] deploy: Configured fallback file 'missing.html' not found in scanned files.
{BANNER}  File Summary:
    Total local files: 1

  Events that would be published:
    • Site Manifest (kind 35128)
    • App Handler (kind 31990)

  Event previews written to:
    out/
      manifest-35128.json
      app-handler-31990.json


── App Handler (kind 31990) ──

@app-handler-31990.json@"
        ),
    );
    assert_eq!(
        fs::read_to_string(project.root().join("other.json")).unwrap(),
        config
    );
}

#[test]
fn announce_all_previews_only_the_unsigned_handler() {
    Project::site().preview(
        &[
            "annc",
            "--all",
            "--dry-run",
            "--dry-run-output",
            "out",
            "--dry-run-show-kinds",
            "31990",
        ],
        "announce",
        format!(
            "{BANNER}  Events that would be published:
    • App Handler (kind 31990)

  Event previews written to:
    out/
      app-handler-31990.json


── App Handler (kind 31990) ──

@app-handler-31990.json@"
        ),
    );
}

#[test]
fn announcement_failures_do_not_start_signing_or_write_events() {
    let project = Project::new();
    let preview = ["announce", "--all", "--dry-run", "--dry-run-output", "out"];
    assert_eq!(
        project.run(
            &preview,
            1,
            "No nsyte project found in this directory.\nRun 'nsyte init' to create a new project.\n"
        ),
        ""
    );
    project.write(".nsite/config.json", MINIMAL);
    assert_eq!(
        project.run(&["announce", "--dry-run", "--dry-run-output", "out"], 1,
            "No publish options specified.\nUse --publish-app-handler, --publish-app-recommendation, or --all\n"),
        ""
    );
    assert_eq!(
        project.run(
            &preview,
            1,
            "No events to preview. Check your app handler configuration.\n"
        ),
        ""
    );
    assert!(!project.root().join("out").exists());
}

#[test]
fn deploy_context_errors_precede_file_scanning() {
    let project = Project::site();
    for (flags, message) in [
        (
            &["--no-config"][..],
            "Missing signing key: --no-config requires --sec for authentication.",
        ),
        (
            &["--no-config", "--sec", "placeholder"],
            "Servers configuration is missing or empty.",
        ),
        (
            &[
                "--no-config",
                "--sec",
                "placeholder",
                "--servers",
                "http://127.0.0.1:3201",
            ],
            "Relays configuration is missing or empty.",
        ),
        (
            &[],
            "Missing signing key: For non-interactive mode, provide --sec, or ensure a bunker is configured in .nsite/config.json.",
        ),
    ] {
        let args = [
            &[
                "deploy",
                "site",
                "-i",
                "--dry-run",
                "--dry-run-output",
                "out",
            ],
            flags,
        ]
        .concat();
        assert_eq!(
            project.run(
                &args,
                1,
                &format!("[ERROR] deploy: Configuration error: {message}\n")
            ),
            format!("✗ {message}\n")
        );
    }
    assert!(!project.root().join("out").exists());
}

#[test]
fn invalid_named_sites_include_the_suggested_flag_only_in_stdout() {
    let project = Project::new();
    for (name, suggestion, message) in [
        (
            "test-",
            "test",
            r#"Site identifier cannot end with a hyphen. Try "test""#,
        ),
        (
            "Bad.Site Name-",
            "Bad.Site Name",
            r#"Site identifier cannot end with a hyphen. Try "Bad.Site Name""#,
        ),
        (
            "Bad Site",
            "badsite",
            r#"Invalid site identifier "Bad Site". Try "badsite" (lowercase, no underscores, max 13 chars)"#,
        ),
        (
            "abcdefghijklmn",
            "abcdefghijklm",
            r#"Site identifier "abcdefghijklmn" is too long (14 chars, max 13). Try "abcdefghijklm""#,
        ),
    ] {
        let args = [&["deploy"], PREVIEW, NO_CONFIG, &["--name", name]].concat();
        assert_eq!(
            project.run(
                &args,
                1,
                &format!("[ERROR] deploy: dTag validation failed: {message}\n")
            ),
            format!("✗ {message}\n\n  Suggestion: Use \"--name {suggestion}\" instead.\n")
        );
    }
    assert!(!project.root().join("out").exists());
}

#[test]
fn broken_project_reports_the_read_error_before_generating_any_previews() {
    let project = Project::new();
    project.write(".nsite/config.json", r#"{"relays":[], "servers":[],}"#);
    let common = "
Failed to parse configuration file:
  Expected double-quoted property name in JSON at position 27 (line 1 column 28)

Please ensure .nsite/config.json contains valid JSON.
[ERROR] config: Failed to read project file: Invalid JSON in configuration file
";
    let deploy = format!(
        "{common}[ERROR] deploy: Deploy command failed: Invalid JSON in configuration file\n"
    );
    assert_eq!(
        project.run(&[&["deploy"], PREVIEW].concat(), 1, &deploy),
        "✗ Deploy command failed: Invalid JSON in configuration file\n"
    );
    let announce = format!(
        "{common}[ERROR] announce: Announce command failed: Invalid JSON in configuration file\n"
    );
    assert_eq!(
        project.run(
            &["annc", "--dry-run", "--all", "--dry-run-output", "out"],
            1,
            &announce
        ),
        "\r\x1b[K✗ Failed to announce: Invalid JSON in configuration file\n"
    );
    assert!(!project.root().join("out").exists());
}
