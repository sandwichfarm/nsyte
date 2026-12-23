//! Read-only diagnostics. Check configured Blossom servers, then compare them
//! with the published server list without contacting unsolicited blob servers.

use std::{collections::HashSet, time::Duration};

use anyhow::{Result, bail};
use bech32::{Bech32, Fe32, Fe32IterExt, Hrp};
use rustic_applesauce::helpers::{DecodeResult, decode_pointer, serialize_url};
use serde_json::{Value, json};

use super::{Output, path_tags, site_type};
use crate::{
    Args, Config, Event, Exit,
    blossom::{self, ServerCheck},
    config,
    manifest::{NAMED_KIND, ROOT_KIND},
    relay, resolve,
    ui::{Logger, bold, cyan, display_url, display_urls, gray, green, red, safe_text, yellow},
    unique,
};

const MANIFESTS: &[u16] = &[ROOT_KIND, NAMED_KIND];

/// Applesauce returns None for every decode failure. Match the reference
/// diagnostics for mistyped public keys without echoing a private key or URI.
fn npub_diagnostic(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let invalid = "Invalid npub format";
    if lower.starts_with("nsec") || lower.starts_with("nbunksec") || lower.contains("://") {
        return invalid.into();
    }
    let len = input.encode_utf16().count();
    if !(8..=5000).contains(&len) {
        return format!(
            "invalid string length: {len} ({}). Expected (8..5000)",
            safe_text(crate::ui::redact(input))
        );
    }
    if lower != input && input.to_ascii_uppercase() != input {
        return "String must be lowercase or uppercase".into();
    }
    let Some((prefix, data)) = lower.rsplit_once('1').filter(|(p, _)| !p.is_empty()) else {
        return r#"Letter "1" must be present between prefix and data only"#.into();
    };
    if data.encode_utf16().count() < 6 {
        return "Data must be at least 6 characters long".into();
    }
    let mut symbols = Vec::new();
    for letter in data.chars() {
        let Ok(value) = Fe32::from_char(letter) else {
            return safe_text(&format!(
                r#"Unknown letter: "{letter}". Allowed: qpzry9x8gf2tvdw0s3jn54khce6mua7l"#
            ));
        };
        symbols.push(value);
    }
    if prefix == "npub" {
        let hrp = Hrp::parse_unchecked("npub");
        let body = symbols.len() - 6;
        let expected: String = symbols
            .into_iter()
            .take(body)
            .with_checksum::<Bech32>(&hrp)
            .chars()
            .skip(prefix.len() + 1 + body)
            .collect();
        if !data.ends_with(&expected) {
            return format!(r#"Invalid checksum in {input}: expected "{expected}""#);
        }
    }
    invalid.into()
}

fn target(args: &Args, config: Option<&Config>) -> Result<(String, String, Vec<String>)> {
    let log = Logger::new("debug");
    let npub = if let Some(npub) = args.pos(0).filter(|s| !s.is_empty()) {
        npub.to_owned()
    } else if let Some(key) = config
        .and_then(|c| c.bunker_pubkey.as_deref())
        .filter(|s| !s.is_empty())
    {
        if !key.len().is_multiple_of(2) || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let message = "Input string must contain hex characters in even length";
            log.error(format!("Debug command failed: SyntaxError: {message}"));
            bail!(message);
        }
        let npub = resolve::npub(key)?;
        log.info(format!("Using npub from bunker config: {npub}"));
        npub
    } else {
        bail!("No npub provided and no bunkerPubkey in config");
    };
    let Some(DecodeResult::Npub(pubkey)) = decode_pointer(&npub) else {
        bail!("Invalid npub: {}", npub_diagnostic(&npub));
    };
    let relays = if let Some(input) = args.get("relays").filter(|s| !s.is_empty()) {
        let relays = resolve::parse_relays_checked(input).inspect_err(|error| {
            log.error(format!("Debug command failed: Error: {error}"));
        })?;
        log.info("Using relays from command line");
        relays
    } else if let Some(c) = config.filter(|c| !c.relays.is_empty()) {
        log.info("Using relays from config");
        c.relays.clone()
    } else {
        bail!("No relays configured and none provided via --relays");
    };
    Ok((npub, pubkey, relays))
}

/// A failed query should still leave the remaining checks and summary available.
async fn fetch(relays: &[String], pubkey: &str, kinds: &[u16], limit: Option<u32>) -> Vec<Event> {
    let log = Logger::new("debug");
    let what = match (kinds, limit) {
        ([kind], _) => format!("kind {kind}"),
        (_, None) => format!("site manifest events (kinds {ROOT_KIND}, {NAMED_KIND})"),
        (MANIFESTS, _) => "site manifest events containing /index.html".into(),
        _ => "kinds 31989, 31990".into(),
    };
    log.debug(format!("Fetching {what} for {pubkey}"));
    let mut filter = json!({"kinds": kinds, "authors": [pubkey]});
    let seconds = if let Some(limit) = limit {
        filter["limit"] = limit.into();
        5
    } else {
        15
    };
    match relay::request(relays, filter, Duration::from_secs(seconds)).await {
        Ok(events) => events.into_iter().map(|seen| seen.event).collect(),
        Err(error) => {
            log.debug(format!("Timeout or error fetching events: {error}"));
            Vec::new()
        }
    }
}

fn show_profile(profile: Option<&Event>, verbose: bool, out: &mut Output<'_>) -> Result<()> {
    if let Some(profile) = profile {
        let details: Value = serde_json::from_str(&profile.content).map_err(|error| {
            let message = if error.is_eof() {
                "Unexpected end of JSON input".to_owned()
            } else {
                error.to_string()
            };
            Logger::new("debug").error(format!("Debug command failed: SyntaxError: {message}"));
            anyhow::anyhow!(message)
        })?;
        out(green("✓ Profile found"));
        if verbose {
            out(gray(format!("{details:#}")));
        }
    } else {
        out(red("✗ Profile not found"));
    }
    Ok(())
}

fn add_relays(
    relays: &mut Vec<String>,
    event: Option<&Event>,
    verbose: bool,
    out: &mut Output<'_>,
) -> bool {
    let Some(event) = event else {
        out(red("✗ No relay list (kind 10002) found"));
        out(yellow("  ⚠ Cannot discover user's preferred relays"));
        return false;
    };
    let found = event.values("r");
    out(green(format!(
        "✓ Found {} relays in kind 10002",
        found.len()
    )));
    if verbose {
        for url in &found {
            out(gray(format!("  - {}", display_url(url))));
        }
    }
    if found.is_empty() {
        return false;
    }
    *relays = unique(relays.drain(..).chain(found));
    out(cyan(format!(
        "  Using {} total relays for further checks",
        relays.len()
    )));
    true
}

fn server_message(result: &ServerCheck, verbose: bool) -> String {
    let url = display_url(&result.url);
    if !result.available {
        let error = result.error.as_deref().unwrap_or("Unknown error");
        return red(format!("  ✗ {url} - {}", safe_text(error)));
    }
    let mut line = format!("  ✓ {url} - Available");
    if let Some(checked) = result.files_checked {
        let found = result.files_found.unwrap_or_default();
        line.push_str(&format!(" ({found}/{checked} files found)"));
        if let Some(check) = &result.hash_verification {
            let hash = check.hash.chars().take(8).collect::<String>();
            if check.valid {
                line.push_str(&green(" ✓ Hash verified"));
                if verbose {
                    line.push_str(&gray(format!(" [{hash}...]")));
                }
            } else {
                line.push_str(&red(" ✗ Hash mismatch!"));
                if verbose {
                    let expected = check.expected_hash.chars().take(8).collect::<String>();
                    line.push_str(&red(format!(" Expected: {expected}..., Got: {hash}...")));
                }
            }
        }
    }
    green(line)
}

async fn check_servers(
    servers: &[String],
    manifests: &[Event],
    verbose: bool,
    out: &mut Output<'_>,
) -> bool {
    if servers.is_empty() {
        out(red("✗ No blossom servers configured"));
        // Only a failed check of a nonempty configured list is critical.
        return false;
    }
    out(cyan(format!(
        "Checking {} servers from config...",
        servers.len()
    )));
    let checks = blossom::check_servers(servers, manifests).await;
    for check in &checks {
        out(server_message(check, verbose));
    }
    let all_unavailable = !checks.iter().any(|check| check.available);
    if all_unavailable {
        out(red(
            "  ⚠ No blossom servers are available - blobs cannot be served!",
        ));
    }
    all_unavailable
}

/// Keep the spelling used by the author for reporting differences. The URL
/// serializer makes the membership check insensitive to equivalent origins.
fn normalized_servers(servers: &[String]) -> Result<Vec<(&str, String)>> {
    servers
        .iter()
        .map(|server| {
            let url = serialize_url(server).map_err(|_| {
                let message = format!("Invalid URL: '{}'", display_url(server));
                Logger::new("debug").error(format!("Debug command failed: TypeError: {message}"));
                anyhow::anyhow!(message)
            })?;
            Ok((server.as_str(), url))
        })
        .collect()
}

fn difference(servers: &[(&str, String)], other: &[(&str, String)]) -> Vec<String> {
    let urls: HashSet<_> = other.iter().map(|(_, url)| url).collect();
    servers
        .iter()
        .filter(|(_, url)| !urls.contains(url))
        .map(|(raw, _)| display_url(raw))
        .collect()
}

fn compare_servers(
    config: Option<&Config>,
    event: Option<&Event>,
    out: &mut Output<'_>,
) -> Result<()> {
    let Some(event) = event else {
        out(gray("  ℹ No published server list (kind 10063) found"));
        return Ok(());
    };
    let published = event.values("server");
    out(gray(format!(
        "  ℹ Found published server list with {} servers",
        published.len()
    )));
    if let Some(config) = config {
        let configured = normalized_servers(&config.servers)?;
        let published = normalized_servers(&published)?;
        let local = difference(&configured, &published);
        let remote = difference(&published, &configured);
        if !local.is_empty() {
            out(yellow(format!(
                "  ⚠ Servers in config but not published: {}",
                local.join(", ")
            )));
        }
        if !remote.is_empty() {
            out(yellow(format!(
                "  ⚠ Servers published but not in config: {}",
                remote.join(", ")
            )));
        }
        if local.is_empty() && remote.is_empty() {
            out(green("  ✓ Config and published server lists match"));
        }
    }
    Ok(())
}

fn show_manifests(events: &[Event], verbose: bool, out: &mut Output<'_>) {
    if events.is_empty() {
        out(red("✗ No site manifest events found"));
        out(yellow("  ⚠ No files have been uploaded to this nsite"));
        return;
    }
    out(green(format!(
        "✓ Found {} site manifest event(s)",
        events.len()
    )));
    let total: usize = events.iter().map(|event| path_tags(event).count()).sum();
    out(gray(format!("  Total files across all manifests: {total}")));
    if verbose {
        out(gray("  Manifest events:"));
        for event in events.iter().take(5) {
            let count = path_tags(event).count();
            out(gray(format!(
                "  - {} ({count} files)",
                site_type(event.tag("d"))
            )));
            for path in path_tags(event).take(3).filter_map(|tag| tag.get(1)) {
                out(gray(format!("    - {}", safe_text(path))));
            }
            if count > 3 {
                out(gray(format!("    ... and {} more files", count - 3)));
            }
        }
    }
}

fn show_handlers(events: &[Event], out: &mut Output<'_>) {
    if events.is_empty() {
        out(yellow("⚠ No app handler events found"));
        out(gray(
            "  This is optional - app handlers help with nsite discovery",
        ));
        return;
    }
    out(green(format!(
        "✓ Found {} app handler events",
        events.len()
    )));
    for (kind, label) in [(31989, "recommendations"), (31990, "announcements")] {
        let count = events.iter().filter(|event| event.kind == kind).count();
        if count > 0 {
            out(gray(format!("  - {count} app {label} (kind {kind})")));
        }
    }
}

fn index_manifest(events: &[Event]) -> Option<&Event> {
    events.iter().find(|event| {
        path_tags(event).any(|tag| {
            matches!(
                tag.get(1).map(String::as_str),
                Some("/index.html" | "index.html")
            )
        })
    })
}

fn pretty_event(title: &str, event: &Event, out: &mut Output<'_>) {
    out(format!("\n{}", bold(cyan(format!("=== {title} ===")))));
    out(format!("{:#}", json!(event)));
}

#[derive(Default)]
struct Summary {
    critical: Vec<&'static str>,
    warnings: Vec<&'static str>,
}

impl Summary {
    fn finish(self, out: &mut Output<'_>) -> Result<()> {
        out(format!("\n{}", bold("=== SUMMARY ===")));
        let failed = !self.critical.is_empty();
        if !failed && self.warnings.is_empty() {
            out(green(
                "✓ All checks passed! The nsite appears to be properly configured.",
            ));
        }
        if failed {
            out(red("\nCritical Issues:"));
            for issue in self.critical {
                out(red(format!("  ✗ {issue}")));
            }
        }
        if !self.warnings.is_empty() {
            out(yellow("\nWarnings:"));
            for warning in self.warnings {
                out(yellow(format!("  ⚠ {warning}")));
            }
        }
        out(format!("\n{}", gray("Debug complete.")));
        if failed { Err(Exit(1).into()) } else { Ok(()) }
    }
}

pub(super) async fn run(args: &Args, out: &mut Output<'_>) -> Result<()> {
    let log = Logger::new("debug");
    log.info("Starting nsite debug...");
    let config = config::read_unvalidated(&config::path(args)).unwrap_or_else(|_| {
        log.debug("No config file found, continuing without it");
        None
    });
    let config = config.as_ref();
    let (npub, pubkey, mut relays) = target(args, config)?;
    let verbose = args.flag("verbose");
    let mut summary = Summary::default();

    out(format!("\n{}", bold("=== NSITE DEBUG REPORT ===")));
    out(gray(format!("npub: {npub}")));
    out(gray(format!("pubkey: {pubkey}")));
    out(gray(format!("Initial relays: {}", display_urls(&relays))));
    out(String::new());

    out(yellow("1. Checking profile (kind 0)..."));
    let discovery = resolve::discovery_or(&["wss://purplepag.es", "wss://user.kindpag.es"]);
    let nsite = resolve::discovery_or(&["wss://relay.nsite.lol"]);
    let profile_relays = unique(discovery.iter().chain(&relays).cloned());
    let profiles = fetch(&profile_relays, &pubkey, &[0], Some(1)).await;
    show_profile(profiles.first(), verbose, out)?;
    if profiles.is_empty() {
        summary.warnings.push("No profile found (kind 0)");
    }

    out(format!(
        "\n{}",
        yellow("2. Checking relay list (kind 10002)...")
    ));
    let list_relays = unique(
        discovery
            .into_iter()
            .chain(nsite.clone())
            .chain(relays.clone()),
    );
    let lists = fetch(&list_relays, &pubkey, &[10002], Some(10)).await;
    if !add_relays(&mut relays, lists.first(), verbose, out) {
        summary
            .critical
            .push("No relay list found (kind 10002) - cannot discover user's relays");
    }
    out(gray("Fetching nsite events for blob verification..."));
    let site_relays = unique(nsite.into_iter().chain(relays.clone()));
    let manifests = fetch(&site_relays, &pubkey, MANIFESTS, None).await;

    out(format!("\n{}", yellow("3. Checking blossom servers...")));
    let servers = config.map_or(&[][..], |c| c.servers.as_slice());
    if check_servers(servers, &manifests, verbose, out).await {
        summary
            .critical
            .push("All blossom servers are unavailable - blobs cannot be served");
    }
    out(gray("  Checking for published server list (kind 10063)..."));
    let published = fetch(&list_relays, &pubkey, &[10063], Some(10)).await;
    compare_servers(config, published.first(), out)?;

    out(format!(
        "\n{}",
        yellow(format!(
            "4. Checking site manifest events (kinds {ROOT_KIND}, {NAMED_KIND})..."
        ))
    ));
    show_manifests(&manifests, verbose, out);
    if manifests.is_empty() {
        summary
            .warnings
            .push("No site manifest events found (kinds 15128, 35128) - no files uploaded yet");
    }

    out(format!("\n{}", yellow("5. Checking app handler events...")));
    let handlers = fetch(&relays, &pubkey, &[31989, 31990], Some(20)).await;
    show_handlers(&handlers, out);
    if handlers.is_empty() {
        summary
            .warnings
            .push("No app handler events found - optional for discovery");
    }

    if args.flag("show-events") {
        out(format!("\n{}", bold("=== EVENT DETAILS ===")));
        for (title, event) in [
            ("Profile Event (Kind 0)", profiles.first()),
            ("Relay List Event (Kind 10002)", lists.first()),
            ("Server List Event (Kind 10063)", published.first()),
        ] {
            if let Some(event) = event {
                pretty_event(title, event, out);
            }
        }

        let retry;
        let index = if let Some(event) = index_manifest(&manifests) {
            Some(event)
        } else {
            out(gray("\nFetching /index.html event..."));
            retry = fetch(&site_relays, &pubkey, MANIFESTS, Some(10)).await;
            index_manifest(&retry)
        };
        if let Some(event) = index {
            pretty_event("Site Manifest Event (contains /index.html)", event, out);
        } else {
            out(format!(
                "\n{}",
                yellow("Note: No /index.html file found in nsite events")
            ));
        }
    }

    summary.finish(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blossom::HashVerification, ui::strip_ansi};

    #[test]
    fn malformed_pointer_diagnostics_do_not_repeat_credentials() {
        for (input, message) in [
            (
                "invalid",
                "invalid string length: 7 (invalid). Expected (8..5000)",
            ),
            (
                "not-an-npub",
                r#"Letter "1" must be present between prefix and data only"#,
            ),
            ("Npub1abc", "String must be lowercase or uppercase"),
            ("npub1abc", "Data must be at least 6 characters long"),
            (
                "npub1invalid",
                r#"Unknown letter: "i". Allowed: qpzry9x8gf2tvdw0s3jn54khce6mua7l"#,
            ),
            (
                "npub1qqqqqq",
                r#"Invalid checksum in npub1qqqqqq: expected "06246s""#,
            ),
            (
                "NPUB1QQQQQQ",
                r#"Invalid checksum in NPUB1QQQQQQ: expected "06246s""#,
            ),
            ("npub106246s", "Invalid npub format"),
            ("nsec1", "Invalid npub format"),
            ("nbunksec1private", "Invalid npub format"),
            ("bunker://invalid", "Invalid npub format"),
            ("note1qqqqqq", "Invalid npub format"),
        ] {
            assert_eq!(npub_diagnostic(input), message);
        }
    }

    #[test]
    fn concise_output_omits_profile_and_manifest_details_and_empty_handler_kinds() {
        let profile = Event {
            content: "{}".into(),
            ..Default::default()
        };
        let mut lines = vec![];
        let mut out = |line: String| lines.push(strip_ansi(&line));
        show_profile(Some(&profile), false, &mut out).unwrap();
        show_manifests(&[Event::default()], false, &mut out);
        show_handlers(
            &[Event {
                kind: 31990,
                ..Default::default()
            }],
            &mut out,
        );
        assert_eq!(
            lines,
            [
                "✓ Profile found",
                "✓ Found 1 site manifest event(s)",
                "  Total files across all manifests: 0",
                "✓ Found 1 app handler events",
                "  - 1 app announcements (kind 31990)",
            ]
        );
    }

    #[test]
    fn published_only_servers_are_reported_without_claiming_a_match() {
        let config = Config {
            servers: vec!["https://primary.example".into()],
            ..Default::default()
        };
        let published = Event {
            kind: 10063,
            tags: vec![
                vec!["server".into(), "https://primary.example/".into()],
                vec!["server".into(), "https://extra.example/".into()],
            ],
            ..Default::default()
        };
        let mut lines = vec![];
        compare_servers(Some(&config), Some(&published), &mut |line| {
            lines.push(strip_ansi(&line))
        })
        .unwrap();
        assert_eq!(
            lines,
            [
                "  ℹ Found published server list with 2 servers",
                "  ⚠ Servers published but not in config: https://extra.example/",
            ]
        );
    }

    #[test]
    fn endpoint_diagnostics_mask_credentialed_event_tags_and_queries() {
        let mut lines = vec![];
        let relay = "wss://user:private@relay.example/";
        let list = Event {
            tags: vec![
                vec!["r".into(), relay.into()],
                vec![
                    "server".into(),
                    "https://mirror.example/?token=private".into(),
                ],
            ],
            ..Default::default()
        };
        let config = Config {
            servers: vec!["https://other.example/?view=private".into()],
            ..Default::default()
        };
        let mut out = |line: String| lines.push(strip_ansi(&line));
        assert!(add_relays(&mut Vec::new(), Some(&list), true, &mut out));
        compare_servers(Some(&config), Some(&list), &mut out).unwrap();
        for available in [true, false] {
            let item = ServerCheck {
                url: "https://login:private@mirror.example/".into(),
                available,
                ..Default::default()
            };
            out(server_message(&item, false));
        }
        let text = lines.join("\n");
        assert!(!text.contains("private"));
        assert_eq!(text.matches("[redacted URL]").count(), 3);
        assert!(text.contains("https://mirror.example/"));
        assert!(text.contains("https://other.example/"));
        let malformed = ["bad host?token=private".into()];
        assert_eq!(
            normalized_servers(&malformed).unwrap_err().to_string(),
            "Invalid URL: 'bad host'"
        );
    }

    #[test]
    fn mismatch_and_missing_blobs_stay_distinct_from_unreachable_server() {
        let mut check = ServerCheck {
            url: "https://mirror.example".into(),
            available: true,
            ..Default::default()
        };
        let report = |item: &ServerCheck, verbose| strip_ansi(&server_message(item, verbose));
        assert_eq!(
            report(&check, false),
            "  ✓ https://mirror.example - Available"
        );
        check.files_checked = Some(2);
        check.files_found = Some(0);
        assert!(report(&check, false).ends_with("(0/2 files found)"));
        check.files_found = Some(1);
        check.hash_verification = Some(HashVerification {
            hash: "0123456789".into(),
            expected_hash: "abcdef0123".into(),
            valid: false,
            download_time: 1,
            file_size: 20,
        });
        assert!(report(&check, false).ends_with("(1/2 files found) ✗ Hash mismatch!"));
        assert!(report(&check, true).ends_with(" Expected: abcdef01..., Got: 01234567..."));
        check.hash_verification.as_mut().unwrap().valid = true;
        assert!(report(&check, false).ends_with("✓ Hash verified"));
        check.available = false;
        assert_eq!(
            report(&check, false),
            "  ✗ https://mirror.example - Unknown error"
        );
    }

    #[test]
    fn invalid_profile_and_published_urls_report_errors() {
        let mut lines = vec![];
        let mut out = |line: String| lines.push(line);
        assert!(show_profile(Some(&Event::default()), false, &mut out).is_err());
        let published = Event {
            tags: vec![vec!["server".into(), "not a url".into()]],
            ..Default::default()
        };
        assert!(compare_servers(Some(&Config::default()), Some(&published), &mut out).is_err());
        let malformed = Config {
            servers: vec!["bad".into()],
            ..Config::default()
        };
        assert_eq!(
            compare_servers(Some(&malformed), Some(&published), &mut out)
                .unwrap_err()
                .to_string(),
            "Invalid URL: 'bad'"
        );
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn preview_caps_files_and_manifests_and_handles_malformed_tags() {
        let entry = Event {
            tags: vec![
                vec!["path".into()],
                vec!["path".into(), "/index.html".into()],
                vec!["path".into(), "/three".into()],
                vec!["path".into(), "/four".into()],
            ],
            ..Default::default()
        };
        let events = vec![entry; 6];
        assert_eq!(index_manifest(&events), events.first());
        let mut lines = vec![];
        show_manifests(&events, true, &mut |line| lines.push(strip_ansi(&line)));
        let text = lines.join("\n");
        assert_eq!(text.matches("root site (4 files)").count(), 5);
        assert_eq!(text.matches("... and 1 more files").count(), 5);
        assert!(text.contains("Total files across all manifests: 24"));
        assert!(!text.contains("/four"));
        let mut lines = vec![];
        show_manifests(&[Event::default()], true, &mut |line| {
            lines.push(strip_ansi(&line))
        });
        assert_eq!(lines.last().unwrap(), "  - root site (0 files)");
    }
}
