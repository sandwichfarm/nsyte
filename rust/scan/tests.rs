use super::detect::{Finding, Pattern};
use super::*;
use std::fs;

const HEX: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const TOKEN: &str = "k5ZLMF8nRH4P6tpE0Aiqs7UVyW2cBm3DKhXfJjG9VwOo";

fn detect(path: &str, content: &str, level: Level) -> Vec<Finding> {
    detect::scan_reader(path, content.as_bytes(), level)
        .unwrap()
        .unwrap()
}

fn patterns(content: &str, level: Level) -> Vec<Pattern> {
    detect("test.txt", content, level)
        .into_iter()
        .map(|f| f.pattern)
        .collect()
}

fn report(files: &[(&str, &str)], level: Level) -> Report {
    Report::from_files(
        level,
        &mut files.iter().map(|(path, content)| {
            (
                path.to_string(),
                detect::scan_reader(path, content.as_bytes(), level),
            )
        }),
    )
}

fn view(width: usize) -> View {
    View {
        width,
        quiet: false,
        verbose: false,
        deploy: false,
    }
}

fn render(report: &Report, view: View) -> String {
    let mut buffer = vec![];
    report.write(&mut buffer, view, |_, _| Ok(false)).unwrap();
    ui::strip_ansi(&String::from_utf8(buffer).unwrap())
}

fn check_exit(result: Result<()>, code: u8) {
    assert_eq!(result.unwrap_err().downcast::<Exit>().unwrap().0, code);
}

#[test]
fn levels_and_lexical_paths() {
    for (input, expected) in [
        (None, Level::Medium),
        (Some("low"), Level::Low),
        (Some("HIGH"), Level::High),
        (Some("Medium"), Level::Medium),
        (Some("invalid"), Level::Medium),
        (Some(""), Level::Medium),
    ] {
        assert_eq!(Level::parse(input, false), expected);
        assert_eq!(Level::parse(Some(expected.name()), true), expected);
    }
    for (input, expected) in [
        ("", "."),
        (".", "."),
        ("./dir", "dir"),
        ("dir/../out", "out"),
        ("./dir/../", "./"),
        ("../dir", "../dir"),
        ("dir/../../foo", "../foo"),
        ("./dist/", "dist/"),
    ] {
        assert_eq!(normalized(input), Path::new(expected));
    }
    #[cfg(unix)]
    {
        assert_eq!(normalized("/../foo"), Path::new("/foo"));
        assert_eq!(normalized("./dist/").to_string_lossy(), "dist/");
    }
}

#[test]
fn levels_are_cumulative_and_keys_use_ascii_boundaries() {
    let nsec = format!("nsec1{}", "q".repeat(58));
    let nbunk = format!("nbunksec1{}", "a".repeat(20));
    let content = format!(
        "const key=\"{nsec}\";\n{nbunk}\nbunker://public-id?secret=hidden\n{HEX}\nAPI_KEY=example\n-----BEGIN RSA PRIVATE KEY-----\n{TOKEN}"
    );
    let expected = [
        Pattern::Nsec,
        Pattern::BunkerSecret,
        Pattern::BunkerUrl,
        Pattern::Hex,
        Pattern::Assignment,
        Pattern::Pem,
        Pattern::Entropy,
    ];
    for (level, count) in [(Level::Low, 3), (Level::Medium, 6), (Level::High, 7)] {
        let hits = detect("test.ts", &content, level);
        assert_eq!(
            hits.iter().map(|f| f.pattern).collect::<Vec<_>>(),
            expected[..count]
        );
        assert_eq!(
            hits.iter().map(|f| f.line).collect::<Vec<_>>(),
            (1..=count).collect::<Vec<_>>()
        );
        assert_eq!(hits[0].preview, "nsec1qqqqqq…qqq");
        assert_eq!(hits[1].preview, "nbunksec1aaa…");
        assert_eq!(hits[2].preview, "bunker://p…");
    }
    let unmatched = format!(
        "nsec1short nbunksec1short bunker://\n{} {HEX}a x{HEX} _{HEX}\nPASSWORD=  ",
        &HEX[1..]
    );
    assert!(patterns(&unmatched, Level::Medium).is_empty());
    assert_eq!(
        patterns(&format!("字{HEX}字"), Level::Medium),
        [Pattern::Hex]
    );
    for prefix in ["", "RSA ", "DSA ", "EC ", "OPENSSH "] {
        let header = format!("-----BEGIN {prefix}PRIVATE KEY-----");
        let hits = detect("notes.txt", &header, Level::Medium);
        assert_eq!(hits[0].preview, header);
        assert_eq!(hits[0].pattern, Pattern::Pem);
    }
}

#[test]
fn assignment_identity_and_preview_are_independent_of_delimiters() {
    let values = [
        "DB_PASSWORD=synthetic-value",
        "DB_PASSWORD: 'synthetic-value'",
        r#"{DB_PASSWORD:"synthetic-value",id:1}"#,
        r#"{"DB_PASSWORD":"synthetic-value","id":2}"#,
        "DB_PASSWORD=`synthetic-value`",
    ];
    let fingerprint = |text| detect("config", text, Level::Medium)[0].fingerprint;
    let original = fingerprint(values[0]);
    for value in values {
        assert_eq!(fingerprint(value), original);
    }
    assert_ne!(fingerprint("BACKUP_PASSWORD=synthetic-value"), original);
    assert_ne!(
        fingerprint("DB_PASSWORD='synthetic#one'"),
        fingerprint("DB_PASSWORD='synthetic#two'")
    );
    for key in [
        "PRIVATE_KEY",
        "SECRET_KEY",
        "secret",
        "SESSION_API_KEY",
        "API_SECRET",
        "TOKEN",
        "db_password",
        "Passphrase",
    ] {
        let hits = detect("x", &format!("{key}=abc"), Level::Medium);
        assert_eq!(hits[0].preview, format!("{key}=…"));
    }
    let cases = [
        (
            r#"{password:"hunter2",user:"bob",id:12345678}"#,
            r#"password:"h…"#,
        ),
        ("x?secret=abc&relay=wss://example.test", "secret=…"),
        ("x?secret=abc#public-state", "secret=…"),
        ("<div>password=abc</div>", "password=…"),
        ("<div password=abc>public-content</div>", "password=…"),
        ("DB_PASSWORD=hunter2hunter2", "DB_PASSWORD=hu…"),
        (
            "SESSION_SECRET=s3cr3t-v4lue-0123456789",
            "SESSION_SECRET=s3c…",
        ),
        ("TOKEN: abc", "TOKEN: …"),
        ("SECRET=#comment", "SECRET=…"),
        ("SECRET='unterminated", "SECRET='un…"),
    ];
    for (content, preview) in cases {
        assert_eq!(detect("a.txt", content, Level::Medium)[0].preview, preview);
    }
    let hits = detect(
        "config.js",
        r#"{PASSWORD:"synthetic-one",API_KEY:"synthetic-two"}"#,
        Level::Medium,
    );
    assert_eq!(hits[0].preview, r#"PASSWORD:"sy…"#);
    assert_eq!(hits[1].preview, r#"API_KEY:"sy…"#);
}

#[test]
fn url_queries_and_overlapping_assignments_never_leak_tails() {
    let text = format!(
        "const url = `bunker://public-id?relay=wss://relay.example.com&secret={HEX}`;API_KEY=\"synthetic\""
    );
    for level in [Level::Medium, Level::High] {
        assert_eq!(
            patterns(&text, level),
            [Pattern::BunkerUrl, Pattern::Assignment]
        );
        let output = render(&report(&[("a.js", &text)], level), view(120));
        assert!(output.contains("bunker://p…"));
        assert!(output.contains("API_KEY=\"s…"));
        assert!(!output.contains(&HEX[..6]));
        assert!(!output.contains(&HEX[60..]));
    }
    let line = format!(
        "VITE_ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789_API_KEY=abc PASSWORD=\"{TOKEN}\" {TOKEN}"
    );
    let hits = detect("config.js", &line, Level::High);
    assert_eq!(hits.len(), 3);
    assert_eq!(
        hits[0].preview,
        "VITE_ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789_API_KEY=…"
    );
    assert_eq!(hits[1].preview, "PASSWORD=\"k5ZLMF…");
    assert_eq!(hits[2].pattern, Pattern::Entropy);
    let output = render(&report(&[("a.txt", TOKEN)], Level::High), view(120));
    assert!(output.contains("Random-looking string"));
    assert!(output.contains("long random-looking strings are often bundled hashes or ids."));
    assert!(!output.contains(TOKEN));
}

#[test]
fn suspicious_names_and_binary_filters() {
    for (filename, pattern) in [
        (".env", Pattern::DotenvFile),
        ("src/.env.local", Pattern::DotenvFile),
        (".env.production", Pattern::DotenvFile),
        ("server.PEM", Pattern::KeyFile),
        ("assets/private.key", Pattern::KeyFile),
        ("cert.p12", Pattern::KeyFile),
        ("cert.PFX", Pattern::KeyFile),
        ("credentials.json", Pattern::CredentialsFile),
        ("Service_Account.JSON", Pattern::CredentialsFile),
        ("service-account.json", Pattern::CredentialsFile),
        ("serviceaccount.json", Pattern::CredentialsFile),
    ] {
        assert!(detect(filename, "", Level::Low).is_empty());
        for level in [Level::Medium, Level::High] {
            let hits = detect(filename, "", level);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].pattern, pattern);
            assert_eq!(hits[0].line, 0);
        }
    }
    for path in [
        "index.html",
        "a.css",
        "b.js",
        "config.json",
        "a.svg",
        "a.txt",
        ".png",
        "README",
        "app.ts",
        "file.xml",
        "a.md",
    ] {
        assert!(!detect::binary_extension(path), "{path}");
        assert!(detect(path, "", Level::High).is_empty());
    }
    for path in [
        "image.png",
        "bundle.js.map",
        "fonts/MAIN.WOFF2",
        "doc.pdf",
        "db.sqlite3",
        "music.mp3",
        "asset.wasm",
        "video.mp4",
        "site.zip",
        "file.br",
        "picture.AVIF",
        "icon.ico",
    ] {
        assert!(detect::binary_extension(path), "{path}");
    }
    for at in [0, 511, 512, 1024] {
        let mut bytes = vec![b'a'; at];
        bytes.extend_from_slice(b"\0\nSECRET=example");
        let result = detect::scan_reader("file", bytes.as_slice(), Level::Medium).unwrap();
        assert_eq!(result.is_none(), at < 512);
    }
    let bytes = b"\xff\nSECRET=example";
    assert_eq!(
        detect::scan_reader("a.svg", &bytes[..], Level::Medium)
            .unwrap()
            .unwrap()[0]
            .line,
        2
    );
}

#[test]
fn groups_repeated_values_without_exposing_them() {
    let repeated = format!("{HEX} {HEX}\n\n\n\n\n\n\n\n\n{HEX}");
    let header = "-----BEGIN RSA PRIVATE KEY-----";
    let pems = format!("{header}\n{header}");
    let result = report(
        &[
            ("page-10.html", HEX),
            ("page-2.html", &repeated),
            (
                "config",
                "DB_PASSWORD=synthetic-value\nDB_PASSWORD='synthetic-value'\nDB_PASSWORD=synthetic-other",
            ),
            ("first.txt", &pems),
            ("second.txt", header),
        ],
        Level::Medium,
    );
    assert_eq!(result.count(), 6);
    assert_eq!(result.likely(), 3);
    let output = render(
        &result,
        View {
            verbose: true,
            ..view(160)
        },
    );
    assert!(output.contains("6 things to review"));
    assert!(output.contains("5 files scanned"));
    assert!(output.contains("3 look like real secrets — remove them before deploying."));
    assert!(
        output.contains("3 may be secrets — 64-char hex is usually a hash, pubkey or event id.")
    );
    assert!(!output.contains(HEX));
    assert!(!output.contains("synthetic-value"));
    assert_eq!(output.matches("DB_PASSWORD=sy…").count(), 2);
    assert_eq!(output.matches("PEM private key").count(), 3);
    assert_eq!(output.matches("e3b0c4…b855").count(), 1);
    let entries: Vec<_> = output
        .lines()
        .filter(|l| l.trim().starts_with("page-"))
        .map(str::trim)
        .collect();
    assert_eq!(
        entries,
        ["page-2.html:1", "page-2.html:10", "page-10.html:1"]
    );
    assert!(output.find("first.txt:1").unwrap() < output.find("first.txt:2").unwrap());
    assert!(output.find("first.txt:2").unwrap() < output.find("second.txt:1").unwrap());
    assert!(output.find("second.txt:1").unwrap() < output.find("DB_PASSWORD").unwrap());
    assert!(output.find("DB_PASSWORD").unwrap() < output.find("2 files  page-2").unwrap());
    assert!(output.contains("config:1, config:2"));
}

#[test]
fn group_rows_scale_to_terminal_and_verbose_locations_cap_at_twenty() {
    let mut fixtures = vec![
        (
            ".env".to_string(),
            "API_KEY=demo_4f8a1c92be7d3e05\nDB_PASSWORD=hunter2hunter2".to_string(),
        ),
        ("notes.txt".to_string(), format!("nsec1{}", "q".repeat(58))),
        (
            "config/signer.txt".to_string(),
            format!(
                "bunker://{}?relay=wss://example.test/&secret=a1b2c3d4",
                "f".repeat(64)
            ),
        ),
    ];
    for i in 1..=240 {
        fixtures.push((
            format!("some/deeply/nested/directory/structure/page-{i}.html"),
            HEX.into(),
        ));
    }
    let inputs: Vec<_> = fixtures
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    let result = report(&inputs, Level::Medium);
    for width in [60, 80, 120, 200] {
        let output = render(&result, view(width));
        let rows: Vec<_> = output
            .lines()
            .filter(|l| {
                l.starts_with("  HIGH") || l.starts_with("  MED") || l.starts_with("  FILE")
            })
            .collect();
        assert_eq!(rows.len(), result.count());
        for row in rows {
            assert!(row.chars().count() <= width, "{width}: {row}");
        }
        assert!(!output.contains("hunter2hunter2"));
        assert!(!output.contains("a1b2c3d4"));
        assert!(!output.contains(HEX));
    }
    let output = render(
        &result,
        View {
            verbose: true,
            ..view(200)
        },
    );
    for expected in [
        "nsec1qqqqqq…qqq",
        "API_KEY=dem…",
        "DB_PASSWORD=hu…",
        "bunker://ffffff…",
        "240 files",
        "page-1.html:1 +239 more",
        "page-20.html:1",
        "… 220 more",
    ] {
        assert!(output.contains(expected), "{expected}");
    }
    assert!(!output.contains("page-21.html:1"));
    assert!(
        render(
            &result,
            View {
                verbose: true,
                ..view(10)
            }
        )
        .contains("… 220 more")
    );
}

#[test]
fn files_groups_and_unreadable_entries_have_distinct_advice() {
    let result = report(
        &[
            ("a/x.pem", ""),
            ("a/y.pem", ""),
            ("a/z.key", ""),
            ("foo/.env", ""),
            ("bar/.env", ""),
            ("service-account.json", ""),
            ("credentials.json", ""),
        ],
        Level::Medium,
    );
    assert_eq!(result.count(), 3);
    let output = render(&result, view(150));
    assert!(output.contains("*.pem, *.key"));
    assert!(output.contains("*.json"));
    assert!(output.contains("7 files have sensitive names — check they are meant to be public."));
    let overlap = render(&report(&[(".env.key", "")], Level::Medium), view(120));
    assert!(overlap.contains("1 file has a sensitive name — check it is meant to be public."));
    let distinct = render(
        &report(&[("a.pem", ""), ("b.key", "")], Level::Medium),
        view(120),
    );
    assert!(distinct.contains("a.pem, b.key"));
    for count in [1, 2] {
        let mut files =
            (0..count).map(|i| (format!("missing-{i}"), Err(io::Error::other("denied"))));
        let result = Report::from_files(Level::Low, &mut files);
        assert_eq!(result.count(), 1);
        assert_eq!(result.skipped, count);
        let text = render(&result, view(100));
        assert!(text.contains("Unreadable file"));
        assert!(text.contains(if count == 1 {
            "1 file could not be read — the scan is incomplete for it."
        } else {
            "2 files could not be read — the scan is incomplete for them."
        }));
    }
}

fn many(values: usize, high: usize) -> Report {
    let mut text = String::new();
    for i in 0..values {
        text.push_str(&format!("API_KEY=example-{i}\n"));
    }
    for i in 0..high {
        text.push_str(&format!("bunker://example-{i}?secret={i}\n"));
    }
    report(
        &[
            ("test.txt", &text),
            (".env", ""),
            ("key.pem", ""),
            ("credentials.json", ""),
        ],
        Level::Medium,
    )
}

#[test]
fn report_collapses_only_lower_priority_values_and_supports_expansion() {
    for (count, high, shown) in [
        (0, 0, 0),
        (10, 0, 10),
        (11, 0, 11),
        (14, 0, 10),
        (14, 12, 0),
        (1, 12, 1),
    ] {
        let output = render(&many(count, high), view(100));
        assert_eq!(output.matches("  HIGH").count(), high);
        assert_eq!(output.matches("  MED ").count(), shown);
        assert_eq!(output.matches("  FILE").count(), 3);
        assert_eq!(output.contains("more — run with -v"), count > shown);
    }
    let result = many(14, 0);
    let verbose = render(
        &result,
        View {
            verbose: true,
            ..view(100)
        },
    );
    assert_eq!(verbose.matches("  MED ").count(), 14);
    let quiet = render(
        &result,
        View {
            quiet: true,
            verbose: true,
            ..view(100)
        },
    );
    assert!(!quiet.contains("  MED "));
    assert!(!quiet.contains("  FILE"));
    assert!(quiet.contains("17 things to review"));
    assert!(quiet.contains("14 may be secrets — check whether they are real credentials."));
    let mut buf = vec![];
    result
        .write(&mut buf, view(100), |_, n| {
            assert_eq!(n, 4);
            Ok(true)
        })
        .unwrap();
    let expanded = ui::strip_ansi(&String::from_utf8(buf).unwrap());
    assert_eq!(expanded.matches("  MED ").count(), 14);
    assert!(expanded.find("  FILE").unwrap() < expanded.find("test.txt:14").unwrap());
    assert!(!expanded.contains("run with -v"));
    check_exit(
        result.write(&mut vec![], view(80), |_, _| Err(Exit(130).into())),
        130,
    );
}

#[test]
fn directory_scan_includes_hidden_and_ignored_files_and_skips_binaries() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join(".git")).unwrap();
    fs::write(dir.join(".git/a.conf"), "SECRET=example").unwrap();
    fs::write(dir.join(".nsyte-ignore"), "*.js").unwrap();
    fs::write(dir.join("app.js"), "TOKEN=do-not-show").unwrap();
    fs::write(dir.join("image.svg"), "<!-- API_KEY=synthetic -->").unwrap();
    fs::write(dir.join("asset.PNG"), "SECRET=abc").unwrap();
    fs::write(dir.join("unknown"), b"\0SECRET=abc").unwrap();
    let report = scan_directory(dir, Level::Medium).unwrap();
    assert_eq!((report.scanned, report.skipped, report.count()), (4, 2, 3));
    let out = render(&report, view(100));
    assert!(out.contains("4 files scanned (2 binary skipped)"));
    assert!(out.contains("a.conf:1"));
    assert!(out.contains("app.js:1"));
    assert!(out.contains("image.svg:1"));
    for path in [dir.join("app.js"), dir.join("missing")] {
        assert_eq!(scan_directory(&path, Level::Low).unwrap().scanned, 0);
    }
}

#[cfg(unix)]
#[test]
fn symlink_files_stay_inside_the_scan_root() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("site");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("inside.txt"), "TOKEN=one").unwrap();
    fs::write(temp.path().join("outside.txt"), "PASSWORD=outside").unwrap();
    symlink("inside.txt", root.join("copy.txt")).unwrap();
    symlink("../outside.txt", root.join("unsafe.txt")).unwrap();
    symlink("absent", root.join("dangling.txt")).unwrap();
    symlink(".", root.join("loop")).unwrap();
    let report = scan_directory(&root, Level::Medium).unwrap();
    assert_eq!((report.scanned, report.skipped, report.count()), (2, 3, 2));
    let out = render(
        &report,
        View {
            verbose: true,
            ..view(120)
        },
    );
    assert!(out.contains("copy.txt:1, inside.txt:1"));
    assert!(out.contains("3 files could not be read"));
    assert!(!out.contains("PASSWORD"));
}

#[test]
fn deploy_gate_declines_by_default_and_requires_explicit_approval() {
    let high = report(
        &[("secrets", "bunker://public-id?secret=hidden")],
        Level::Low,
    );
    let maybe = report(&[("notes", "token=synthetic")], Level::Medium);
    for (r, expected) in [
        (&high, "1 likely secret(s) found. Deploy anyway?"),
        (&maybe, "Deploy with the items above?"),
    ] {
        let mut calls = 0;
        let mut approve = |_: &str| {
            calls += 1;
            Ok(true)
        };
        check_exit(review(r, false, &mut approve), 1);
        check_exit(
            review(r, true, &mut |prompt| {
                assert_eq!(prompt, expected);
                Ok(false)
            }),
            1,
        );
        review(r, true, &mut approve).unwrap();
        assert_eq!(calls, 1);
        check_exit(review(r, true, &mut |_| Err(Exit(130).into())), 130);
    }
    let scan = render(&high, view(100));
    assert!(scan.contains("1 thing to review"));
    assert!(scan.contains("1 looks like a real secret — remove it before deploying."));
    let deploy = render(
        &high,
        View {
            deploy: true,
            ..view(100)
        },
    );
    assert!(deploy.contains("remove it or add the files to .nsyte-ignore."));
}

#[tokio::test]
async fn deploy_preflight_checks_only_the_included_files() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("index.html"), "<body>Hi</body>").unwrap();
    fs::write(dir.join("config.js"), "TOKEN=synthetic").unwrap();
    fs::write(dir.join("image.png"), "SECRET=hidden").unwrap();
    let file = |path: &str| FileEntry {
        path: path.into(),
        ..Default::default()
    };
    let safe = [file("/index.html"), file("/image.png")];
    let unsafe_files = [file("/config.js")];
    let args = Args::parse_from(["deploy", dir.to_str().unwrap(), "--non-interactive"]).unwrap();
    preflight(&args, dir, &[]).await.unwrap();
    preflight(&args, dir, &safe).await.unwrap();
    preflight(&Args::default(), dir, &safe).await.unwrap();
    preflight(&args.with("scan-level", "low"), dir, &unsafe_files)
        .await
        .unwrap();
    preflight(&args.with("skip-secrets-scan", "true"), dir, &unsafe_files)
        .await
        .unwrap();
    check_exit(preflight(&args, dir, &unsafe_files).await, 1);
    let tokens = (0..14)
        .map(|i| format!("TOKEN=example-{i}\n"))
        .collect::<String>();
    fs::write(dir.join("config.js"), tokens).unwrap();
    check_exit(preflight(&args, dir, &unsafe_files).await, 1);
    check_exit(preflight(&args, dir, &[file("/missing")]).await, 1);
    fs::write(dir.join("config.js"), "nbunksec1qqqqqqqqqqqqqqqqqqqq").unwrap();
    check_exit(
        preflight(&args.with("scan-level", "low"), dir, &unsafe_files).await,
        1,
    );
}

#[tokio::test]
async fn standalone_scan_status_tracks_findings() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let args = Args::parse_from([
        "scan",
        dir.to_str().unwrap(),
        "--scan-level",
        "unknown",
        "-q",
    ])
    .unwrap();
    run(&args).await.unwrap();
    fs::write(dir.join("test.txt"), "token=abc").unwrap();
    check_exit(run(&args).await, 1);
    run(&args.with("scan-level", "low")).await.unwrap();
    let clean = render(&report(&[("test", "clean")], Level::Low), view(80));
    assert!(clean.contains("No secrets found · 1 file scanned · low level · "));
}

#[test]
fn narrow_location_cells_keep_the_first_path_tail_and_count() {
    let result = report(
        &[("a-deeply-nested/path/first.txt", HEX), ("second.txt", HEX)],
        Level::Medium,
    );
    let output = render(&result, view(65));
    assert!(output.contains("first.txt:1 +1 more"));
    assert!(!output.contains("second.txt:1"));
}

#[test]
fn redaction_and_assignment_boundaries_match_javascript_unicode_semantics() {
    let content = "API_KEY=🍍🍍🍍🍍\nTOKEN=hello🍍🍍🍍🍍🍍\nSECRET=\u{feff}abcdef\u{feff}public-text\nbunker://url\u{feff}TOKEN=x";
    let hits = detect("utf8.txt", content, Level::Medium);
    let previews: Vec<_> = hits.iter().map(|f| f.preview.as_str()).collect();
    assert_eq!(
        previews,
        [
            "API_KEY=�…",
            "TOKEN=he…",
            "SECRET=\u{feff}a…",
            "bunker://…",
            "TOKEN=…"
        ]
    );
    assert_eq!(utf16_slice("é😀a", 1, 2), "😀");
    // Unicode NEXT LINE is whitespace in Rust, but not in ECMAScript.
    // It must not split an unquoted value or change its grouping identity.
    let next_line = detect(
        "utf8.txt",
        "TOKEN=alpha\u{85}bravo\nTOKEN='alpha\u{85}bravo'\nTOKEN=alpha bravo",
        Level::Medium,
    );
    assert_eq!(next_line.len(), 3);
    assert_eq!(next_line[0].fingerprint, next_line[1].fingerprint);
    assert_ne!(next_line[0].fingerprint, next_line[2].fingerprint);
}

#[test]
fn terminal_controls_in_untrusted_fields_are_never_executed() {
    let result = report(
        &[("a\nb\x1b[2J.txt", "TOKEN=\x1b[2J-synthetic-value")],
        Level::Medium,
    );
    let output = render(&result, view(120));
    assert!(output.contains("a�b�[2J.txt:1"));
    assert!(output.contains("TOKEN=�[2…"));
}

#[test]
fn output_failures_abort_the_report_before_prompting_or_continuing() {
    fn check_short_writes(
        report: &Report,
        mode: View,
        expand: fn(&mut dyn Write, usize) -> Result<bool>,
    ) {
        let mut full = vec![];
        report.write(&mut full, mode, expand).unwrap();
        // Exhaust the output stream just before each newline, including
        // inside verbose and expanded rows, hints, and every verdict.
        for (index, _) in full.iter().enumerate().filter(|(_, byte)| **byte == b'\n') {
            let mut buf = vec![0; index];
            let error = report.write(&mut &mut buf[..], mode, expand).unwrap_err();
            assert_eq!(
                error.downcast::<io::Error>().unwrap().kind(),
                io::ErrorKind::WriteZero
            );
        }
    }
    let long = many(14, 1);
    check_short_writes(&long, view(80), |_, _| Ok(false));
    check_short_writes(&long, view(80), |_, _| Ok(true));
    check_short_writes(&report(&[], Level::High), view(80), |_, _| Ok(false));
    let unreadable = Report::from_files(
        Level::Low,
        &mut (0..21).map(|i| (format!("missing-{i}"), Err(io::Error::other("denied")))),
    );
    check_short_writes(
        &unreadable,
        View {
            verbose: true,
            ..view(80)
        },
        |_, _| Ok(false),
    );
    let error = prompt_expand(&mut &mut [][..], 1, read_key).unwrap_err();
    assert_eq!(
        error.downcast::<io::Error>().unwrap().kind(),
        io::ErrorKind::WriteZero
    );
}

#[test]
fn expansion_prompt_responds_to_one_key_and_clears_after_read_errors() {
    let mut output = vec![];
    assert!(prompt_expand(&mut output, 4, || Ok(b'E')).unwrap());
    assert_eq!(
        ui::strip_ansi(&String::from_utf8(output.clone()).unwrap()),
        "  … 4 more   e  show all   any other key: continue\r"
    );
    assert!(!prompt_expand(&mut output, 4, || Ok(b'x')).unwrap());
    check_exit(prompt_expand(&mut output, 4, || Ok(3)).map(|_| ()), 130);
    output.clear();
    let error = prompt_expand(&mut output, 4, || Err(io::Error::other("read failed"))).unwrap_err();
    assert_eq!(error.to_string(), "read failed");
    assert!(output.ends_with(b"\r\x1b[2K"));
}

#[test]
fn report_never_prints_keys_hidden_in_paths() {
    let nsec = format!("nsec1{}", "q".repeat(58));
    let bunker = format!("nbunksec1{}", "x".repeat(30));
    let name = format!("{nsec}/{bunker}/{HEX}.pem");
    let result = report(&[(&name, "TOKEN=example")], Level::Medium);
    let output = render(
        &result,
        View {
            verbose: true,
            ..view(512)
        },
    );
    assert!(output.contains("nsec1"));
    assert!(output.contains("nbunksec1"));
    assert!(!output.contains(&nsec));
    assert!(!output.contains(&bunker));
    assert_eq!(
        detect::display_path("foo/API_KEY=hidden-payload"),
        "foo/API_KEY=…"
    );
    let header = "-----BEGIN PRIVATE KEY-----";
    let paths = report(
        &[("SECRET=one.pem", header), ("SECRET=two.pem", header)],
        Level::Medium,
    );
    assert_eq!(paths.likely(), 2);
    assert!(render(&paths, view(120)).contains("2 files have sensitive names"));
    assert!(!output.contains(HEX));
    assert_eq!(
        detect::display_path("bunker://url?secret=hidden"),
        "bunker://…"
    );
}

#[test]
fn failed_initial_and_partial_reads_are_reported_as_incomplete() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("read failed"))
        }
    }
    for bytes in ["", "TOKEN=synthetic\n"] {
        let input = bytes.as_bytes().chain(BufReader::new(Failure));
        let result = detect::scan_reader(".env", input, Level::Medium);
        assert!(result.is_err());
        let report = Report::from_files(
            Level::Medium,
            &mut std::iter::once(("config".into(), result)),
        );
        assert_eq!((report.scanned, report.skipped, report.count()), (0, 1, 1));
        assert!(render(&report, view(120)).contains("Unreadable file"));
    }
}

#[tokio::test]
async fn invalid_directory_reports_scan_error() {
    let mut args = Args::default();
    args.positional.push("invalid\0directory".into());
    let error = run(&args).await.unwrap_err();
    assert!(error.to_string().contains("Error scanning for secrets"));
}
