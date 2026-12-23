//! A pipe uses a fixed 80-column report. Only the elapsed time varies.
use super::{PNG, Project};
use regex::Regex;

impl Project {
    #[track_caller]
    fn scan(&self, args: &[&str], code: i32, expected: &str) {
        let stdout = self.run(args, code, "");
        let elapsed = Regex::new(r" · [0-9]+ms\n").unwrap();
        assert_eq!(
            elapsed.replace(&stdout, " · <time>ms\n"),
            expected,
            "stdout of {args:?}"
        );
    }
}

#[test]
fn clean_scans_report_binary_skips_and_normalize_levels() {
    let project = Project::new();
    project.write("site/readme.txt", "Welcome!\n");
    project.write("site/image.png", PNG);
    project.scan(
        &["scan", "site", "--scan-level", "mixed"],
        0,
        "Unknown scan level \"mixed\", defaulting to \"medium\".
Scanning site for secrets (medium level)...

  No secrets found · 1 file scanned (1 binary skipped) · medium level · <time>ms

",
    );
    project.scan(
        &["scan", "missing"],
        0,
        "Scanning missing for secrets (medium level)...

  No secrets found · 0 files scanned · medium level · <time>ms

",
    );
}

#[test]
fn scan_groups_and_redacts_values_and_distinguishes_sensitive_filenames() {
    let project = Project::new();
    let hex = "a".repeat(64);
    project.write("site/readme.txt", "Welcome!\n");
    project.write("site/image.png", PNG);
    project.write("site/p10.txt", format!("a\nb\n{hex}\n{hex}\n"));
    project.write("site/p2.txt", format!("{hex}\n"));
    project.write(
        "site/client.pem",
        "-----BEGIN PRIVATE KEY-----\nplaceholder\n",
    );
    project.write("site/.env.local", "hello\n");

    let header = "Scanning site for secrets (medium level)...

  4 things to review · 5 files scanned (1 binary skipped) · medium level · <time>ms

";
    let values = "  HIGH  PEM private key         -----BEGIN PRIVATE …  client.pem:1
  MED   64-char hex             aaaaaa…aaaa           p2.txt:1 +2 more
";
    let locations = "          p2.txt:1
          p10.txt:3
          p10.txt:4
";
    let names = "  FILE  .env file               .env.local            .env.local
  FILE  Key / certificate file  client.pem            client.pem

";
    let verdict = "  1 looks like a real secret — remove it before deploying.
  1 may be a secret — 64-char hex is usually a hash, pubkey or event id.
  2 files have sensitive names — check they are meant to be public.

";
    project.scan(
        &["scan", "site"],
        1,
        &format!("{header}{values}{names}{verdict}"),
    );
    project.scan(&["scan", "site", "-q"], 1, &format!("{header}{verdict}"));
    project.scan(
        &["scan", "site", "-v"],
        1,
        &format!("{header}{values}{locations}{names}{verdict}"),
    );
    project.scan(
        &["scan", "site", "--scan-level", "LoW"],
        0,
        "Scanning site for secrets (low level)...

  No secrets found · 5 files scanned (1 binary skipped) · low level · <time>ms

",
    );
}

#[test]
fn high_sensitivity_scan_masks_secret_assignments() {
    let project = Project::new();
    project.write("site/pages.txt", "API_KEY = \"abc123456789xyz\"\n");
    project.scan(
        &["scan", "site", "--scan-level", "HiGh"],
        1,
        "Scanning site for secrets (high level)...

  1 thing to review · 1 file scanned · high level · <time>ms

  MED   Secret assignment  API_KEY = \"ab…  1 file  pages.txt:1

  1 may be a secret — check whether they are real credentials.

",
    );
}

#[test]
fn scan_in_a_pipe_limits_rows_and_verbose_locations_without_waiting_for_a_key() {
    let project = Project::new();
    let values: String = (1..=12).map(|i| format!("{i:064x}\n")).collect();
    project.write("site/pages.txt", values);
    let rows: String = (1..=10)
        .map(|i| format!("  MED   64-char hex  000000…{i:04x}  1 file  pages.txt:{i}\n"))
        .collect();
    project.scan(
        &["scan", "site"],
        1,
        &format!(
            "Scanning site for secrets (medium level)...

  12 things to review · 1 file scanned · medium level · <time>ms

{rows}  … 2 more — run with -v to list everything

  12 may be secrets — 64-char hex is usually a hash, pubkey or event id.

"
        ),
    );

    project.write("site/pages.txt", format!("{}\n", "a".repeat(64)).repeat(22));
    let lines: String = (1..=20)
        .map(|i| format!("          pages.txt:{i}\n"))
        .collect();
    project.scan(
        &["scan", "site", "--verbose"],
        1,
        &format!(
            "Scanning site for secrets (medium level)...

  1 thing to review · 1 file scanned · medium level · <time>ms

  MED   64-char hex  aaaaaa…aaaa  1 file  pages.txt:1 +21 more
{lines}          … 2 more

  1 may be a secret — 64-char hex is usually a hash, pubkey or event id.

"
        ),
    );
}

#[test]
fn closed_input_and_noninteractive_display_never_prompt_outside_ci() {
    let project = Project::new();
    let values: String = (1..=12).map(|i| format!("TOKEN=example-{i}\n")).collect();
    project.write("site/config.ini", values);
    for mode in ["interactive", "non-interactive"] {
        let output = project
            .command(&["scan", "site"])
            .env_remove("CI")
            .env("NSITE_DISPLAY_MODE", mode)
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{mode}: {text}");
        assert!(output.stderr.is_empty());
        assert!(text.contains("12 things to review"));
        assert_eq!(text.matches("  MED ").count(), 10);
        assert!(text.contains("… 2 more — run with -v to list everything"));
        assert!(!text.contains("any other key"));
    }
}

#[test]
fn low_level_scan_redacts_nostr_patterns_and_the_entire_bunker_query() {
    let project = Project::new();
    // Inert pattern matches only. Neither string has a valid checksum.
    project.write(
        "site/demo.txt",
        format!(
            "nsec1{}\nnbunksec1{}\nbunker://example.test?relay=ws://127.0.0.1&secret=fixturewert\n",
            "q".repeat(58),
            "a".repeat(23)
        ),
    );
    project.scan(
        &["scan", "site", "--scan-level", "low"],
        1,
        "Scanning site for secrets (low level)...

  3 things to review · 1 file scanned · low level · <time>ms

  HIGH  Nostr private key  nsec1qqqqqq…qqq  1 file  demo.txt:1
  HIGH  Bunker secret      nbunksec1aaa…    1 file  demo.txt:2
  HIGH  Bunker URL         bunker://ex…     1 file  demo.txt:3

  3 look like real secrets — remove them before deploying.

",
    );
}
