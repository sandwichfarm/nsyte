use super::*;
use crate::{
    Args,
    ui::{self, strip_ansi},
};
use std::{fs, process::Command};

#[test]
fn thresholds_and_labels() {
    for (name, level) in [
        ("debug", Level::Debug),
        ("info", Level::Info),
        ("warn", Level::Warn),
        ("error", Level::Error),
        ("none", Level::Off),
    ] {
        assert_eq!(Level::parse(name), level);
        assert_eq!(
            strip_ansi(&level.format("src", "text")),
            format!("[{}] src: text", name.to_uppercase())
        );
    }
    assert_eq!(Level::parse(""), Level::Info);
    assert_eq!(Level::parse("unknown"), Level::Off);
    assert!(Level::Success > Level::Off && Level::Info < Level::Warn);
    let muted = Logger {
        namespace: "test".into(),
        minimum: Level::Off,
    };
    muted.error("hidden");
    muted.success("done");
}

#[test]
fn redact_before_file_queue_or_console() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = LogState::default();
    let path = state.open(dir.path()).unwrap();
    assert_eq!(path, dir.path().join("nsyte.log"));
    state.queue = Some(Vec::new());
    let secrets = [
        format!("secret nsec1{}", "q".repeat(20)),
        format!("secret NBUNKSEC1{}", "a".repeat(21)),
        "bunker://test.example/?secret=value".to_owned(),
        "nostrconnect://test.example/?secret=value".to_owned(),
        format!("secret {}", "a".repeat(64)),
    ];
    for secret in &secrets {
        assert_eq!(redact(secret), REDACTED);
        assert_eq!(Logger::new(secret).namespace, REDACTED);
        assert!(state.record(Level::Warn, "auth", secret, false).is_none());
    }
    let queue = state.take_queue(false);
    assert_eq!(queue.len(), secrets.len());
    let file = fs::read_to_string(path).unwrap();
    assert!(file.contains("[INFO] logger: Debug logging enabled - writing to"));
    assert_eq!(file.matches(REDACTED).count(), secrets.len());
    for (secret, (level, line)) in secrets.iter().zip(queue) {
        assert_eq!(level, Level::Warn);
        assert_eq!(strip_ansi(&line), format!("[WARN] auth: {REDACTED}"));
        assert!(!file.contains(secret));
        let direct = state.record(Level::Error, "auth", secret, true).unwrap();
        assert_eq!(strip_ansi(&direct), format!("[ERROR] auth: {REDACTED}"));
    }
    assert_eq!(redact("a short hash: deadbeef"), "a short hash: deadbeef");
    assert_eq!(redact("nsec1q"), "nsec1q");
    assert!(state.open(&dir.path().join("missing/dir")).is_err());
    let blocked = tempfile::tempdir().unwrap();
    fs::create_dir(blocked.path().join("nsyte.log")).unwrap();
    assert!(state.open(blocked.path()).is_err());
}

#[cfg(unix)]
#[test]
fn debug_log_replaces_links_and_has_private_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("unrelated");
    fs::write(&target, "preserve").unwrap();
    symlink(&target, dir.path().join("nsyte.log")).unwrap();
    let path = LogState::default().open(dir.path()).unwrap();
    assert_eq!(fs::read_to_string(target).unwrap(), "preserve");
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
}

#[test]
fn progress_queue_preserves_order_and_filters_interactive_output() {
    let mut state = LogState::default();
    for level in [Level::Debug, Level::Info, Level::Warn, Level::Success] {
        assert!(state.record(level, "x", "msg", true).is_none());
    }
    assert!(state.record(Level::Error, "x", "msg", true).is_some());
    for interactive in [true, false] {
        state.queue = Some(Vec::new());
        for level in [Level::Info, Level::Warn, Level::Error] {
            assert!(state.record(level, "x", "msg", interactive).is_none());
        }
        for level in [Level::Success, Level::Debug] {
            assert_eq!(
                state.record(level, "x", "msg", interactive).is_some(),
                !interactive
            );
        }
        let queue = state.take_queue(interactive);
        if interactive {
            assert!(queue.is_empty());
        } else {
            assert_eq!(
                queue.iter().map(|(level, _)| *level).collect::<Vec<_>>(),
                [Level::Info, Level::Warn, Level::Error]
            );
        }
        assert!(state.take_queue(interactive).is_empty());
    }
}

// Use a child test process so each startup sees its own display environment
// without mutating process-global options shared by unrelated parallel tests.
#[test]
fn process_output_and_binary_download() {
    const CASE: &str = "NSYTE_LOG_TEST_CASE";
    if let Ok(case) = env::var(CASE) {
        let mut args = Args::default();
        args.command = case.clone();
        if case == "deploy" {
            args = args.with("non-interactive", "true").with("verbose", "true");
        }
        ui::configure(&args);
        let log = Logger::new("probe");
        log.debug("debug-token");
        begin_progress();
        log.info("info-token");
        log.warn("warn-token");
        log.error("error-token");
        log.success("success-token");
        end_progress();
        let status = ui::StatusDisplay::new();
        if case == "download" {
            let progress = ui::ProgressRenderer::new(1, &[]);
            progress.start();
            progress.update_count(1);
            progress.complete(true, "downloaded");
            // An abandoned server upload must flush the log queue even on a pipe.
            let interrupted = ui::ProgressRenderer::new(1, &["a".into()]);
            interrupted.start();
            log.warn("abandoned-upload-token");
            drop(interrupted);
        }
        if case == "status" {
            status.update("checking");
            status.add_message("note");
            status.success("sent");
            status.error("denied");
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (case, level, display) in [
        ("get", "debug", "interactive"),
        ("deploy", "debug", "interactive"),
        ("status", "info", "interactive"),
        ("download", "warn", "non-interactive"),
        ("invalid", "debug", "debug"),
    ] {
        let tmp = if case == "invalid" {
            dir.path().join("missing")
        } else {
            dir.path().to_owned()
        };
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "ui::logger::tests::process_output_and_binary_download",
                "--nocapture",
            ])
            .env(CASE, case)
            .env("LOG_LEVEL", level)
            .env("NSITE_DISPLAY_MODE", display)
            .env("TMPDIR", &tmp)
            .env("TMP", &tmp)
            .env("TEMP", &tmp)
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .output()
            .unwrap();
        let out = String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        let err = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{out}\n{err}");
        if case == "get" {
            assert!(!out.contains("-token") && !out.contains("Debug logging enabled"));
            assert!(err.contains("Debug logging enabled") && err.contains("info-token"));
        } else if case == "deploy" {
            assert!(out.contains("Display mode set to non-interactive"));
            assert!(out.contains("Verbose mode set to true"));
            assert!(out.contains("[INFO] probe: info-token") && out.contains("debug-token"));
            assert!(err.contains("[ERROR] probe: error-token"));
        } else if case == "status" {
            assert!(!out.contains("-token") && !err.contains("-token"));
            assert!(
                out.contains(
                    "\r\x1b[Kchecking\r\x1b[Knote\nchecking\r\x1b[K✓ sent\n\r\x1b[K✗ denied\n"
                ),
                "{out:?}"
            );
        } else if case == "download" {
            assert!(out.contains(" | ETA: 0s"), "{out:?}");
            assert!(out.contains("abandoned-upload-token"));
            assert!(
                out.contains("warn-token")
                    && out.contains("success-token")
                    && !out.contains("info-token")
            );
            assert!(err.contains("error-token"));
        } else {
            assert!(err.contains("Failed to initialize log file"));
        }
    }
}
