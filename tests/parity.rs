//! CLI contract captured from nsyte 0.29.2 at 8a95c55. Fixtures retain
//! alignment, wraps, option hints and command order. Trim only right padding
//! and strip ANSI so this suite does not require Deno or a particular terminal.
use std::process::{Command, Output};
use std::str;

const BIN: &str = env!("CARGO_BIN_EXE_nsyte");
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn cli(args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    Command::new(BIN)
        .args(args)
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("NSYTE_TEST_MODE", "true")
        .env("NSYTE_DISABLE_KEYCHAIN", "true")
        .env("NO_COLOR", "1")
        .env_remove("FORCE_COLOR")
        .env_remove("NSITE_DISPLAY_MODE")
        .env_remove("LOG_LEVEL")
        .env("NSYTE_DISCOVERY_RELAYS", "")
        .env("NSYTE_BROADCAST_RELAYS", "")
        .env("NSYTE_DEFAULT_SERVERS", "")
        .output()
        .unwrap()
}

fn visible(data: &[u8]) -> String {
    nsyte::ui::strip_ansi(str::from_utf8(data).unwrap())
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_command_and_bunker_subcommand_matches_the_reference_help() {
    let mut count = 0;
    let reference = include_str!("parity/help.txt").replace("\r\n", "\n");
    for section in reference.split("@@ ").skip(1) {
        let (command, expected) = section.split_once('\n').unwrap();
        let mut args = command.split_whitespace().skip(1).collect::<Vec<_>>();
        args.push("--help");
        let output = cli(&args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            visible(&output.stderr)
        );
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(
            visible(&output.stdout),
            expected
                .trim_end_matches('\n')
                .to_owned()
                .replace("{version}", VERSION)
                + "\n",
            "{args:?}"
        );
        count += 1;
    }
    assert_eq!(count, 29);
}

#[test]
fn version_formats_and_no_argument_help() {
    assert_eq!(
        cli(&["--version"]).stdout,
        format!("nsyte {VERSION}\n").as_bytes()
    );
    assert_eq!(cli(&["-V"]).stdout, format!("{VERSION}\n").as_bytes());
    assert_eq!(cli(&[]).stdout, cli(&["--help"]).stdout);
    assert_eq!(
        cli(&["--help", "--version"]).stdout,
        cli(&["--help"]).stdout
    );
    assert_eq!(cli(&["bunker"]).stdout, cli(&["bunker", "--help"]).stdout);
    assert_eq!(
        cli(&["--help", "bunker", "connect"]).stdout,
        cli(&["bunker", "connect", "-h"]).stdout
    );
    assert_eq!(
        cli(&["--config", "other.json", "deploy", "--help"]).stdout,
        cli(&["dpl", "-h"]).stdout
    );
}

#[cfg(unix)]
#[test]
fn version_remains_available_after_the_working_directory_disappears() {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("gone");
    std::fs::create_dir(&cwd).unwrap();
    // Remove only this child's empty directory before starting nsyte.
    // A failed cwd lookup must not block a command that needs no project.
    let output = Command::new("/bin/sh")
        .args(["-c", r#"rmdir "$1" && exec "$2" --version"#, "test"])
        .arg(&cwd)
        .arg(BIN)
        .current_dir(&cwd)
        .env("HOME", home.path())
        .env("NSYTE_TEST_MODE", "true")
        .env("NSYTE_DISABLE_KEYCHAIN", "true")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, format!("nsyte {VERSION}\n").as_bytes());
    assert!(!cwd.exists());
}

#[test]
fn negative_flags_and_variadic_accounts_preserve_their_diagnostics() {
    // The documented execution-only negation is absent from Cliffy's help
    // table. Verify both orders and the nested global help form.
    let usage = cli(&["bunker", "connect", "--help"]).stdout;
    for args in [
        ["bunker", "connect", "--no-persist", "--help"],
        ["bunker", "connect", "-h", "--no-persist"],
        ["--help", "bunker", "connect", "--no-persist"],
    ] {
        let output = cli(&args);
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, usage);
        assert_eq!(
            output.stderr,
            b"  error: Unknown option \"--no-persist\". Did you mean option \"--persist\"?\n\n"
        );
    }
    let duplicate = cli(&["deploy", "--no-config", "--no-config", "site"]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(visible(&duplicate.stderr).contains("Option \"--no-config\" can only occur once"));
    // Both arguments reach the account validator.
    let migration = cli(&["bunker", "migrate", &"1".repeat(64), "bad-account"]);
    assert_eq!(migration.status.code(), Some(1));
    assert!(visible(&migration.stderr).contains("Invalid pubkey format: bad-account"));
}

#[test]
fn parse_errors_preserve_streams_namespaces_and_exit_statuses() {
    for (command, namespace, context) in [
        ("deploy", "error-utils", "Error deploying site"),
        ("status", "error-utils", "Error checking site status"),
        ("list", "error-utils", "Error listing files"),
        ("sites", "error-utils", "Error listing sites"),
        ("snapshot", "error-utils", "Error creating snapshot"),
        ("delete", "delete", "Error deleting"),
        ("undeploy", "undeploy", "Error undeploying"),
        ("run", "run", "Error running resolver server"),
        ("serve", "serve", "Error serving directory"),
        ("download", "download", "Error downloading files"),
    ] {
        let result = cli(&[command, "--relays"]);
        let error = format!("{context}: Missing value for option \"--relays\".");
        assert_eq!(result.status.code(), Some(1), "{command}");
        assert!(result.stdout.is_empty(), "{command}");
        let stderr = visible(&result.stderr);
        if command == "serve" {
            assert!(stderr.contains("Unknown option \"--relays\"."), "{stderr}");
        } else {
            assert_eq!(
                stderr,
                format!("[ERROR] {namespace}: {error}\nError: {error}")
            );
        }
    }
    for (args, message) in [
        (
            &["deply"][..],
            "Unknown command \"deply\". Did you mean command \"deploy\"?",
        ),
        (&["put", "one"], "Missing argument: remote-path"),
        (&["put"], "Missing argument(s): local-file, remote-path"),
        (&["--config"], "Missing value for option \"--config\"."),
        (
            &["bunker", "list", "extra"],
            "No arguments allowed for command \"nsyte bunker list\".",
        ),
        (&["--version", "scan"], "Too many arguments: scan"),
        (
            &["--version", "--help"],
            "Option \"--help\" cannot be combined with other options.",
        ),
        (
            &["--config", "a", "--config", "b"],
            "Option \"--config\" can only occur once, but was found several times.",
        ),
    ] {
        let result = cli(args);
        assert_eq!(result.status.code(), Some(2), "{args:?}");
        assert!(
            visible(&result.stdout).starts_with("\nUsage:   nsyte"),
            "{args:?}"
        );
        assert_eq!(visible(&result.stderr), format!("  error: {message}\n"));
    }
    let scan = cli(&["scan", "first", "second"]);
    assert_eq!(scan.status.code(), Some(1));
    assert_eq!(
        visible(&scan.stderr),
        "Error scanning for secrets: Too many arguments: second"
    );
    let bad_time = cli(&["--created-at", "-1"]);
    assert_eq!(bad_time.status.code(), Some(1));
    assert!(visible(&bad_time.stderr).contains("Invalid --created-at value \"-1\"."));
}

#[test]
fn compatibility_aliases_warn_before_dispatch() {
    for (args, alias, command) in [
        (
            &["upload", "missing", "-i", "--no-config", "--dry-run"][..],
            "upload",
            "deploy",
        ),
        (&["purge", "--dry-run", "--yes"], "purge", "delete"),
    ] {
        assert_eq!(
            cli(&[alias, "--help"]).stdout,
            cli(&[command, "--help"]).stdout
        );
        let result = cli(args);
        let stdout = visible(&result.stdout);
        assert!(
            stdout.contains(&format!(
                "The '{alias}' command is deprecated. Please use '{command}' instead."
            )),
            "{stdout}"
        );
    }
}

#[test]
fn malformed_overrides_cannot_fall_back_to_default_network_targets() {
    for args in [
        &[
            "run",
            "--relays",
            "bad host",
            "--port",
            "65536",
            "--no-open",
        ][..],
        &["delete", "--relays", "bad host", "--dry-run", "--yes"],
        &["undeploy", "--relays", "bad host", "--dry-run", "--yes"],
    ] {
        let result = cli(args);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        assert_eq!(
            visible(&result.stderr),
            "Error: Invalid relay URL: bad host"
        );
    }

    // With a valid relay, an out-of-range port still prevents the gateway
    // from starting a server or opening the browser.
    let result = cli(&[
        "run",
        "--relays",
        "localhost:4831",
        "--port",
        "65536",
        "--no-open",
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(visible(&result.stderr), "Error: Invalid port number");
}

#[test]
fn invalid_relay_errors_keep_the_read_commands_context() {
    let key = "1".repeat(64);
    for (command, context) in [
        ("list", "Error listing files"),
        ("sites", "Error listing sites"),
        ("status", "Error checking site status"),
    ] {
        let result = cli(&[command, "--pubkey", &key, "--relays", "bad host"]);
        assert_eq!(result.status.code(), Some(1), "{command}");
        let message = format!("{context}: Invalid relay URL: bad host");
        assert_eq!(
            visible(&result.stderr),
            format!("[ERROR] error-utils: {message}\nError: {message}")
        );
    }
}

#[test]
fn announce_never_falls_back_to_publishing_after_prompt_eof() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.json");
    std::fs::write(&config, r#"{"relays":[],"servers":[]}"#).unwrap();
    let result = cli(&[
        "announce",
        "--all",
        "--prompt-sec",
        "--config",
        config.to_str().unwrap(),
    ]);
    assert_eq!(result.status.code(), Some(1));
    let stderr = visible(&result.stderr);
    assert_eq!(
        stderr.matches("Enter your nsec or nbunksec:").count(),
        3,
        "{stderr}"
    );
    assert!(
        stderr.contains("Failed to read a valid secret after 3 attempts."),
        "{stderr}"
    );
}
