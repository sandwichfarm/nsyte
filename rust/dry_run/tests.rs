use super::*;
use std::fs;

fn args(command: &str) -> Args {
    let mut args = Args::default().with("dry-run", "true");
    args.command = command.into();
    args
}

fn event(kind: u16) -> Template {
    Template {
        kind,
        created_at: 1700000000,
        tags: vec![vec!["path".into(), "/index.html".into(), "abc123".into()]],
        content: String::new(),
    }
}

#[test]
fn filters_keep_valid_numeric_prefixes_and_kind_zero() {
    assert_eq!(parse_kinds("15128, 31990"), [15128, 31990]);
    assert_eq!(
        parse_kinds(" 0,foo,0x5,0Xf, +31990extra,65535,0, -0,3.8,1e3"),
        [0, 5, 15, 31990, 65535, 0, 0, 3, 1]
    );
    for invalid in ["", "abc", ",,,", "-7,65536,0x,++5,∞,☀"] {
        assert!(parse_kinds(invalid).is_empty());
    }
}

#[test]
fn default_directory_uses_utc_date_and_minute() {
    let before = Utc::now();
    let dir = default_output_dir();
    let after = Utc::now();
    let name = dir.file_name().unwrap().to_str().unwrap();
    assert!(
        [before, after]
            .iter()
            .any(|time| name == time.format("nsyte-dry-run-%Y-%m-%d-%H%M").to_string())
    );
    assert_eq!(name.len(), "nsyte-dry-run-2026-04-04-0912".len());
}

#[test]
fn preview_labels_and_filenames_match_each_command() {
    for (command, kind, expected, stem) in [
        ("deploy", 15128, "Site Manifest", "manifest"),
        ("deploy", 35128, "Site Manifest", "manifest"),
        ("deploy", 31990, "App Handler", "app-handler"),
        ("deploy", 0, "Profile", "profile"),
        ("deploy", 10002, "Relay List", "relay-list"),
        ("deploy", 10063, "Server List", "server-list"),
        ("deploy", 7, "Event", "event"),
        ("announce", 31990, "App Handler", "app-handler"),
        ("snapshot", 5128, "Snapshot", "snapshot"),
        ("put", 35128, "Updated Site Manifest", "put-manifest"),
        ("delete", 5, "Delete root site", "delete"),
        (
            "undeploy",
            5,
            "Delete root site Manifest",
            "undeploy-delete",
        ),
    ] {
        let template = event(kind);
        let preview = Preview::new(&args(command), &template, None);
        assert_eq!(preview.label, format!("{expected} (kind {kind})"));
        assert_eq!(preview.filename, format!("{stem}-{kind}.json"));
    }
    let template = event(5);
    for (cmd, suffix) in [("delete", ""), ("undeploy", " Manifest")] {
        let preview = Preview::new(&args(cmd).with("name", "a/blog"), &template, None);
        assert_eq!(
            preview.label,
            format!("Delete named site \"a/blog\"{suffix} (kind 5)")
        );
        assert!(!preview.filename.contains("a/blog"));
    }
}

#[test]
fn deploy_summary_filters_stdout_without_filtering_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("new").join("events");
    let args = args("deploy")
        .with("dry-run-output", dir.to_str().unwrap())
        .with("dry-run-show-kinds", "31990,invalid,31990");
    let mut site = event(15128);
    site.tags
        .push(vec!["path".into(), "/404.html".into(), "abc123".into()]);
    let handler = Template {
        kind: 31990,
        tags: vec![vec!["d".into(), "app".into()]],
        ..event(31990)
    };
    let events = [
        Preview::new(&args, &site, Some("ignored")),
        Preview::new(&args, &handler, None),
    ];
    let mut stdout = Vec::new();
    output(&mut stdout, &args, &events, Some(1))?;
    let plain = ui::strip_ansi(&String::from_utf8(stdout)?);
    let summary = format!(
        "\n  ┌─────────────────────────────────────────────┐\n  │  [DRY RUN] No changes will be made          │\n  └─────────────────────────────────────────────┘\n\n  File Summary:\n    Total local files: 1\n\n  Events that would be published:\n    • Site Manifest (kind 15128)\n    • App Handler (kind 31990)\n\n  Event previews written to:\n    {}/\n      manifest-15128.json\n      app-handler-31990.json\n\n\n── App Handler (kind 31990) ──\n\n",
        dir.display()
    );
    let manifest = fs::read_to_string(dir.join("manifest-15128.json"))?;
    let app = fs::read_to_string(dir.join("app-handler-31990.json"))?;
    assert_eq!(plain, format!("{summary}{app}"));
    assert_eq!(
        manifest,
        format!("{}\n", serde_json::to_string_pretty(&site)?)
    );
    assert!(manifest.contains("\n  \"kind\": 15128,"));
    assert_eq!(serde_json::from_str::<Template>(&app)?, handler);
    assert_eq!(fs::read_dir(dir)?.count(), 2);
    Ok(())
}

#[test]
fn put_includes_manifest_pubkey_and_single_transfer() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let args = args("put")
        .with("dry-run-output", tmp.path().to_str().unwrap())
        .with("dry-run-show-kinds", "15128");
    let site = event(15128);
    let preview = Preview::new(&args, &site, Some("abc"));
    let mut stdout = Vec::new();
    output(&mut stdout, &args, &[preview], Some(1))?;
    let text = ui::strip_ansi(&String::from_utf8(stdout)?);
    assert!(text.contains("    Total local files: 1\n    Files to transfer: 1\n"));
    let actual = fs::read_to_string(tmp.path().join("put-manifest-15128.json"))?;
    assert_eq!(
        actual,
        r#"{
  "kind": 15128,
  "pubkey": "abc",
  "created_at": 1700000000,
  "content": "",
  "tags": [
    [
      "path",
      "/index.html",
      "abc123"
    ]
  ]
}
"#
    );
    assert!(text.ends_with(&actual));
    Ok(())
}

#[test]
fn no_file_summary_or_json_without_matching_options() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let args = args("snapshot").with("dry-run-output", tmp.path().to_str().unwrap());
    let template = event(5128);
    let mut stdout = Vec::new();
    let events = [Preview::new(&args, &template, None)];
    output(&mut stdout, &args, &events, None)?;
    let plain = ui::strip_ansi(&String::from_utf8(stdout)?);
    assert!(plain.contains("    • Snapshot (kind 5128)"));
    assert!(!plain.contains("File Summary"));
    assert!(!plain.contains("created_at"));
    assert!(plain.ends_with("      snapshot-5128.json\n\n"));
    Ok(())
}

#[test]
fn inspect_only_nonempty_deploys_from_a_terminal() -> Result<()> {
    use std::{env, process::Command};

    const TEST: &str = "dry_run::tests::inspect_only_nonempty_deploys_from_a_terminal";
    const PROMPT: &str = "Press Enter to open the event inspector";
    const PIPE: &str = "NSYTE_PIPED_PREVIEW_TEST";
    let interactive = crate::test_pty::in_prompt_child();
    if interactive || env::var_os(PIPE).is_some() {
        assert_eq!(io::stdin().is_terminal(), interactive);
        let deploy = args("deploy").with("dry-run-output", "previews");
        show_with_files(&deploy, &[], None, 0)?;
        assert_eq!(fs::read_dir("previews")?.count(), 0);
        let manifest = event(15128);
        show_with_files(&deploy, std::slice::from_ref(&manifest), None, 1)?;
        let preview = fs::read("previews/manifest-15128.json")?;
        assert_eq!(serde_json::from_slice::<Template>(&preview)?, manifest);
        return Ok(());
    }

    // Give the command EOF even when the test runner has a controlling terminal.
    let tmp = tempfile::tempdir()?;
    let result = Command::new(env::current_exe()?)
        .args(["--exact", TEST, "--nocapture"])
        .current_dir(tmp.path())
        .env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .env(PIPE, "1")
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let stdout = ui::strip_ansi(&String::from_utf8(result.stdout)?);
    assert!(stdout.contains("Total local files: 0"));
    assert!(stdout.contains("manifest-15128.json"));
    assert!(!stdout.contains(PROMPT));

    let home = tempfile::tempdir()?;
    let eof = if cfg!(windows) { b"\x1a" } else { b"\x04" };
    let screen = crate::test_pty::answer_prompt(home.path(), TEST, PROMPT, eof)?;
    assert_eq!(screen.matches(PROMPT).count(), 1);
    assert!(screen.contains("manifest-15128.json"));
    Ok(())
}

#[test]
fn previews_can_be_replaced_and_disabled_for_interactive_terminals() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().to_str().unwrap();
    let deploy = args("deploy")
        .with("dry-run-output", dir)
        .with("non-interactive", "true");
    fs::write(tmp.path().join("manifest-15128.json"), "old")?;
    let template = event(15128);
    show_with_files(&deploy, std::slice::from_ref(&template), None, 1)?;
    let actual = fs::read_to_string(tmp.path().join("manifest-15128.json"))?;
    assert_eq!(serde_json::from_str::<Template>(&actual)?, template);
    let put = args("put").with("dry-run-output", dir);
    show(&put, &[template], Some("pub"))?;
    assert!(
        fs::read_to_string(tmp.path().join("put-manifest-15128.json"))?
            .contains("\"pubkey\": \"pub\"")
    );
    Ok(())
}

#[test]
fn output_failure_has_context_and_does_not_report_success() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let site = event(15128);
    let blocked = tmp.path().join("file");
    fs::write(&blocked, "untouched")?;
    let blocked_file = tmp.path().join("manifest-15128.json");
    fs::create_dir(&blocked_file)?;
    for (path, expected) in [
        (blocked.as_path(), "Failed to create preview directory"),
        (tmp.path(), "Failed to write preview"),
    ] {
        let args = args("deploy").with("dry-run-output", path.to_str().unwrap());
        let mut stdout = Vec::new();
        let err = output(
            &mut stdout,
            &args,
            &[Preview::new(&args, &site, None)],
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains(expected));
        assert!(err.to_string().contains(path.to_str().unwrap()));
        assert!(!String::from_utf8(stdout)?.contains("Event previews written to"));
    }
    assert_eq!(fs::read_to_string(blocked)?, "untouched");
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    Ok(())
}

#[cfg(unix)]
#[test]
fn existing_symlink_is_replaced_without_writing_its_target() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let original = tmp.path().join("unrelated");
    fs::write(&original, "keep")?;
    let output = tmp.path().join("manifest-15128.json");
    std::os::unix::fs::symlink(&original, &output)?;
    Preview::new(&args("deploy"), &event(15128), None).write_to(tmp.path())?;
    assert!(!output.is_symlink());
    assert_eq!(fs::read_to_string(original)?, "keep");
    Ok(())
}

#[test]
fn temporary_directory_precedence_ignores_empty_environment_values() {
    let one = Some("one".into());
    let two = Some("two".into());
    let empty = Some("".into());
    assert_eq!(
        temp_parent([one.clone(), two.clone(), None]),
        Path::new("one")
    );
    assert_eq!(
        temp_parent([empty.clone(), two.clone(), one]),
        Path::new("two")
    );
    assert_eq!(temp_parent([None, empty.clone(), two]), Path::new("two"));
    assert_eq!(temp_parent([None, empty, None]), Path::new("/tmp"));
}

#[test]
fn interrupted_writes_propagate_during_each_section() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().to_str().unwrap();
    let args = args("put")
        .with("dry-run-output", dir)
        .with("dry-run-show-kinds", "15128");
    let file = event(15128);
    let events = [Preview::new(&args, &file, Some("pub"))];
    let mut stdout = Vec::new();
    output(&mut stdout, &args, &events, Some(1))?;
    let full = String::from_utf8(stdout)?;
    for marker in [
        "[DRY RUN]",
        "Total local files",
        "Files to transfer",
        "Events that",
        "• Updated",
        "Event previews written",
        dir,
        "put-manifest",
        "── Updated",
        "created_at",
    ] {
        let n = full.find(marker).unwrap();
        let mut partial = vec![0; n];
        let error = output(&mut partial.as_mut_slice(), &args, &events, Some(1)).unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(partial, &full.as_bytes()[..n]);
    }
    Ok(())
}

#[test]
fn handler_kind_prefixes_keep_javascript_sign_and_precision() {
    assert_eq!(parse_int(" -456after"), Some(-456.0));
    assert_eq!(parse_int("\u{feff}+0xFfffg"), Some(65535.0));
    assert_eq!(parse_int("\u{85}42"), None);
    assert_eq!(parse_int("-0X0").unwrap().to_bits(), (-0.0_f64).to_bits());
    assert_eq!(parse_int("9007199254740993"), Some(9007199254740992.0));
    assert_eq!(
        parse_int("0x1000000000000080000"),
        Some(4.722366482869645e21)
    );
    assert_eq!(
        parse_int("0x1000000000000080001"),
        Some(4.722366482869646e21)
    );
    assert_eq!(
        parse_int(&format!("0x{}", "f".repeat(300))),
        Some(f64::INFINITY)
    );
    assert_eq!(parse_int(&format!("0x{}7", "0".repeat(300))), Some(7.0));
}
