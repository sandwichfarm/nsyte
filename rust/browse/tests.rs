//! Keyboard, viewport, and offline session tests. All networks are loopback only.
use std::{
    future::pending,
    sync::{Arc, Mutex},
};

use axum::{Router, http::StatusCode, routing::head};
use crossterm::event::{
    Event as Input,
    KeyCode::{self, *},
    KeyEvent, KeyEventKind, KeyModifiers,
};
use futures_util::stream;
use serde_json::json;
use tokio::{net::TcpListener, time::timeout};

use super::*;
use super::{menu::Credential, state::File};
use crate::{
    Config, Event, Template,
    manifest::{NAMED_KIND, ROOT_KIND},
    relay::{self, Seen, mock::MockRelay},
    ui::strip_ansi,
};

const WIDE: Size = Size {
    cols: 200,
    rows: 35,
};
const SMALL: Size = Size { cols: 80, rows: 8 };

fn raw_tags(tags: &[&[&str]]) -> Vec<Vec<String>> {
    tags.iter()
        .map(|t| t.iter().copied().map(String::from).collect())
        .collect()
}

fn key(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn keys(
    codes: impl IntoIterator<Item = KeyCode>,
) -> impl futures_util::Stream<Item = io::Result<Input>> + Unpin {
    stream::iter(
        codes
            .into_iter()
            .map(|code| Ok(key(code)))
            .collect::<Vec<_>>(),
    )
}

fn fixture() -> State {
    let event = Arc::new(Event {
        id: "cd".repeat(32),
        pubkey: "ee".repeat(32),
        tags: raw_tags(&[&["title", "test"], &["path", "/a/file.txt", "hash"]]),
        created_at: 1700000000,
        kind: ROOT_KIND,
        ..Default::default()
    });
    let files = [
        "/a/file.txt",
        "/a/pics/é.png",
        "/a/style.css",
        "/b/main.js",
        "/index.html",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, path)| File {
        path: path.into(),
        hash: format!("{i:02x}").repeat(32),
        event: Arc::clone(&event),
        ignored: i == 2,
        relays: vec!["wss://two.example/".into(), "wss://one.example/".into()],
        servers: vec!["https://s.example".into()],
    })
    .collect();
    let mut state = State::new(
        files,
        resolve::npub(&event.pubkey).unwrap(),
        "Test Site".into(),
        true,
    );
    state.servers = vec!["https://s.example".into()];
    state.status = ui::gray("Ready");
    state
}

fn rendered(state: &State, size: Size) -> vt100::Parser {
    let mut out = vec![];
    let mut input = stream::pending();
    let mut terminal = Terminal::new(size, &mut input, &mut out);
    terminal.draw(screen::browser(state, size)).unwrap();
    let mut vt = vt100::Parser::new(size.rows as _, size.cols as _, 0);
    vt.process(&out);
    vt
}

fn text(state: &State, size: Size) -> String {
    rendered(state, size).screen().contents()
}

fn type_text(state: &mut State, value: &str) {
    for c in value.chars() {
        state.key(Char(c), SMALL);
    }
}

#[test]
fn traversal_skips_directories_preserves_focus_across_resize_and_clamps_at_edges() {
    let mut state = fixture();
    assert_eq!(state.current().unwrap().path, "/a/file.txt");
    for (code, expected, page) in [
        (Up, "/a/file.txt", 0),
        (Left, "/a/file.txt", 0),
        (Down, "/a/pics/é.png", 3),
        (Down, "/a/style.css", 3),
        (Down, "/b/main.js", 6),
        (Down, "/index.html", 6),
        (Down, "/index.html", 6),
        (Right, "/index.html", 6),
        (Up, "/b/main.js", 6),
        (Left, "/a/pics/é.png", 3),
        (PageUp, "/a/file.txt", 0),
        (Right, "/a/pics/é.png", 3),
        (PageDown, "/b/main.js", 6),
        (Home, "/a/file.txt", 0),
        (End, "/index.html", 6),
    ] {
        state.key(code, SMALL);
        assert_eq!(state.current().unwrap().path, expected);
        assert_eq!(state.page_start(SMALL), page);
        assert_eq!(state.page_start(WIDE), 0);
    }
    assert!(matches!(state.key(Char('i'), SMALL), Action::Identity));
    assert!(matches!(state.key(Char('q'), SMALL), Action::Back));
    assert!(matches!(state.key(Char('d'), SMALL), Action::Render));
    assert!(matches!(state.mode, Mode::List));
}

#[test]
fn deselecting_in_the_full_list_keeps_focus_and_other_selections() {
    let mut state = fixture();
    state.key(Char(' '), WIDE);
    state.key(End, WIDE);
    state.key(Char(' '), WIDE);
    let rows = state.rows.len();
    let focus = state.focus;
    state.key(Char(' '), WIDE);
    assert!(!state.selected_only);
    assert_eq!(state.rows.len(), rows);
    assert_eq!(state.focus, focus);
    assert_eq!(state.current().unwrap().path, "/index.html");
    assert_eq!(state.targets().len(), 1);
    assert_eq!(state.targets()[0].path, "/a/file.txt");
    assert!(text(&state, WIDE).contains("View Selected [1]"));
}

#[test]
fn multi_selection_and_live_filters_retain_real_paths_and_empty_results_are_safe() {
    let mut state = fixture();
    assert_eq!(state.targets().len(), 1);
    state.key(Char(' '), SMALL);
    state.key(End, SMALL);
    state.key(Char(' '), SMALL);
    assert_eq!(state.targets().len(), 2);
    assert!(text(&state, WIDE).contains("View Selected [2]"));
    assert!(text(&state, SMALL).contains("a Clear"));
    state.key(Char('s'), SMALL);
    assert!(text(&state, WIDE).contains("View All [2]"));
    assert_eq!(state.rows.len(), 3);
    state.key(Char(' '), SMALL);
    assert_eq!(state.targets().len(), 1);
    state.key(Char('a'), SMALL);
    assert!(state.selected.is_empty());
    assert_eq!(state.rows.len(), 8);
    state.key(Char('s'), SMALL);
    type_text(&mut state, "/PICS/É");
    assert_eq!(state.current().unwrap().path, "/a/pics/é.png");
    assert!(text(&state, WIDE).contains("Filter: PICS/É_"));
    state.key(Backspace, SMALL);
    state.key(Down, SMALL);
    state.key(Enter, SMALL);
    assert!(text(&state, WIDE).contains("(filtered: PICS/)"));
    assert!(text(&state, WIDE).contains("Filtered: PICS/"));
    state.status = ui::yellow("Checking visible files... 1/2");
    let checking = text(&state, WIDE);
    assert!(checking.contains("Checking visible files... 1/2"));
    assert!(!checking.contains("Filtered: PICS/"));
    state.key(Esc, SMALL);
    assert_eq!(state.rows.len(), 8);
    type_text(&mut state, "/03030303");
    assert_eq!(state.current().unwrap().path, "/b/main.js");
    state.key(Esc, SMALL);
    type_text(&mut state, "/no such path");
    assert!(state.rows.is_empty());
    state.key(Enter, SMALL);
    assert!(state.targets().is_empty());
    for code in [
        Enter,
        Delete,
        Backspace,
        Char(' '),
        Left,
        Right,
        Down,
        Up,
        Home,
        End,
    ] {
        assert!(matches!(state.key(code, SMALL), Action::Render));
        assert!(matches!(state.mode, Mode::List));
    }
    assert!(text(&state, WIDE).contains("R:✗ Broken S:✗ Broken"));
    state.key(Esc, SMALL);
    assert!(state.current().is_some());
}

#[test]
fn list_details_and_legend_use_stable_symbols_highlighting_and_real_screen_columns() {
    let mut state = fixture();
    let full = rendered(&state, WIDE);
    let list = full.screen().contents();
    for label in [
        "nsyte browse [npub1",
        "• Test Site",
        "▲ one.example/",
        "▼ two.example/",
        "■ s.example",
        "[/]─────┐",
        "R:◐ Weak S:⚠ Fragile",
        "├─ file.txt [00000000...00000000]",
        "│  └─ é.png",
        "↑↓ Navigate",
        "←→ Pages",
        "SPACE Select",
        "q Sites",
        "Ready",
    ] {
        assert!(list.contains(label), "missing {label}");
    }
    assert!(full.screen().hide_cursor());
    state.key(Down, SMALL);
    assert!(text(&state, SMALL).contains("[/a/pics]"));
    state.key(Enter, SMALL);
    let detail = text(&state, WIDE);
    for label in [
        "File Details",
        "Path: /a/pics/é.png",
        "SHA256:",
        "Event ID:",
        "Created:",
        "Found on Relays:",
        "Available on Servers:",
        "Event JSON:",
        "1 │ {",
        "\"title\"",
        "Any key Back to list",
    ] {
        assert!(detail.contains(label), "missing {label}");
    }
    state.key(Char('q'), SMALL);
    assert!(matches!(state.mode, Mode::List));
    state.multiple_sites = false;
    assert!(text(&state, SMALL).contains("q Quit"));
    state.key(Char('/'), SMALL);
    assert!(!rendered(&state, WIDE).screen().hide_cursor());
    state.key(Esc, SMALL);
    state.deleting.insert(state.current().unwrap().path.clone());
    for code in [Delete, Backspace] {
        assert!(matches!(state.key(code, SMALL), Action::Render));
        assert!(matches!(state.mode, Mode::List));
    }
    assert!(text(&state, WIDE).contains("é.png"));
    for cols in [1, 3, 10, 23, 40, 80] {
        for rows in [1, 2, 4, 8, 24] {
            let frame = text(&state, Size::new(cols, rows));
            for line in frame.lines() {
                assert!(ui::width(line) <= cols as usize);
            }
        }
    }
}

// Match the 166 × 32 Deno recording of three loopback relays and three mirrors.
fn check_reference_highlight(color: bool) {
    use vt100::Color;

    let size = Size::new(166, 32);
    let mut state = fixture();
    state.site = "Field Notes".into();
    state.npub =
        resolve::npub("4f355bdcb7cc0af728ef3cceb9615d90684bb5b2ca5f859ab0f0b704075871aa").unwrap();
    state.relays = (52486..=52488)
        .map(|p| format!("ws://127.0.0.1:{p}/"))
        .collect();
    state.servers = (52489..=52491)
        .map(|p| format!("http://127.0.0.1:{p}"))
        .collect();
    for (file, path) in state.files.iter_mut().zip([
        "/about.html",
        "/assets/css/print.css",
        "/assets/css/site.css",
        "/assets/icons/compass.svg",
        "/sitemap.xml",
    ]) {
        file.path = path.into();
        file.relays.clone_from(&state.relays);
        file.servers.clone_from(&state.servers);
    }
    state.focus = 0;
    state.rebuild();
    state.key(Down, size);
    assert_eq!(state.current().unwrap().path, "/assets/css/print.css");
    let list = rendered(&state, size);
    let header = list.screen().rows(0, 166).next().unwrap();
    let prefix = concat!(
        "nsyte browse [npub1fu64hh9...gy4eg9] • Field Notes ",
        "▲ 127.0.0.1:52486 ▼ 127.0.0.1:52487 ▲ 127.0.0.1:52488 ",
    );
    state.key(Char(' '), size);
    state.key(Down, size);
    let selected = rendered(&state, size);
    if color {
        assert_eq!(header, format!("{prefix}■ 127.0.0.1:5248..."));
        assert_eq!(list.screen().cell(0, 52).unwrap().fgcolor(), Color::Idx(8));
        for (frame, shade) in [(&list, 5), (&selected, 13)] {
            assert_eq!(
                frame.screen().cell(6, 105).unwrap().bgcolor(),
                Color::Idx(shade)
            );
            assert_eq!(
                frame.screen().cell(6, 106).unwrap().bgcolor(),
                Color::Default
            );
        }
    } else {
        assert_eq!(
            header,
            format!("{prefix}■ 127.0.0.1:52489 ● 127.0.0.1:52490 ◆ 127.0.0.1:52491")
        );
        assert_eq!(list.screen().cell(6, 7).unwrap().contents(), ">");
        assert_eq!(selected.screen().cell(6, 7).unwrap().contents(), "*");
    }
    state.key(Enter, size);
    assert_eq!(text(&state, size).lines().next().unwrap(), header);
    state.key(Esc, size);
    type_text(&mut state, "/print");
    state.key(Enter, size);
    assert_eq!(text(&state, size).lines().next().unwrap(), header);
}

#[test]
fn highlighted_rows_distinguish_focus_from_selection_with_and_without_color() -> Result<()> {
    use std::{env, process::Command};

    // The style palette is initialized once per process. Isolate each color
    // preference without changing the environment of concurrently running tests.
    const CASE: &str = "NSYTE_TEST_BROWSE_COLORS";
    if let Ok(case) = env::var(CASE) {
        check_reference_highlight(case == "color");
        return Ok(());
    }
    for (case, force) in [("plain", ""), ("color", "1")] {
        let result = Command::new(env::current_exe()?)
            .args([
                "--exact",
                "browse::tests::highlighted_rows_distinguish_focus_from_selection_with_and_without_color",
            ])
            .env(CASE, case)
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", force)
            .output()?;
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"));
    }
    Ok(())
}

#[test]
fn endpoint_credentials_are_hidden_in_the_legend_and_source_lists() {
    let mut state = fixture();
    state.relays = vec!["wss://user:private@relay.example".into()];
    state.servers = vec!["https://store?token=hidden".into()];
    state.files[0].relays.clone_from(&state.relays);
    state.files[0].servers.clone_from(&state.servers);
    for mode in [Mode::List, Mode::Detail] {
        state.mode = mode;
        let frame = text(&state, WIDE);
        assert!(!frame.contains("private"));
        assert!(!frame.contains("token"));
        assert!(!frame.contains("hidden"));
        assert!(frame.contains("[redacted URL]"));
        assert!(frame.contains("store"));
    }
}

#[test]
fn partial_availability_uses_the_legend_indices_and_omits_unknown_creation_time() {
    let mut state = fixture();
    state.servers.insert(0, "https://absent.example".into());
    state.files[0].relays = vec!["wss://two.example/".into()];
    Arc::make_mut(&mut state.files[0].event).created_at = 0;
    let list = text(&state, WIDE);
    let row = list.lines().find(|line| line.contains("file.txt")).unwrap();
    assert!(row.starts_with("▼   ●"), "{row}");
    assert!(!row.contains(['▲', '■']));

    state.key(Enter, WIDE);
    let detail = text(&state, WIDE);
    assert!(detail.contains("Path: /a/file.txt"));
    assert!(detail.contains("▼ wss://two.example/"));
    assert!(detail.contains("● https://s.example"));
    assert!(!detail.contains("wss://one.example/"));
    assert!(!detail.contains("https://absent.example"));
    assert!(!detail.contains("Created:"));
    assert!(detail.contains("Event JSON:"));
}

#[test]
fn hostile_metadata_and_terminal_controls_never_escape_their_line() {
    let mut state = fixture();
    state.site = "\x1b[2Jhost\nname".into();
    state.files[0].path = "/a/\x1b]0;owned\x07.txt".into();
    state.files[0].hash = "a\nb".into();
    state.rebuild();
    // vt100 discards Unicode replacement characters, so inspect the escaped bytes directly.
    let mut input = stream::pending();
    let mut output = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut output);
    terminal.draw(screen::browser(&state, WIDE)).unwrap();
    let frame = String::from_utf8(output).unwrap();
    assert_eq!(frame.matches("\x1b[2J").count(), 1);
    assert!(frame.contains("�[2Jhost�name"));
    assert!(frame.contains("�]0;owned�.txt"));
    assert!(frame.contains("[a�b]"));
}

#[test]
fn filters_accept_unicode_and_reject_terminal_controls_while_credentials_require_ascii() {
    let mut state = fixture();
    type_text(&mut state, "/é\t\x1b");
    assert_eq!(state.filter, "é");
    assert_eq!(state.current().unwrap().path, "/a/pics/é.png");
    state.key(Esc, SMALL);

    state.key(Delete, SMALL);
    type_text(&mut state, "y é\tes");
    assert!(matches!(&state.mode, Mode::Confirm(value) if value == "y es"));
    state.key(Esc, SMALL);

    state.mode = Mode::AuthMenu;
    type_text(&mut state, "1ab é\tcd");
    let Action::Authenticate(value) = state.key(Enter, SMALL) else {
        panic!("expected masked credentials");
    };
    assert_eq!(value.as_str(), "abcd");
}

#[test]
fn confirmation_requires_exact_yes_and_all_signing_inputs_are_masked() {
    let mut state = fixture();
    state.key(Delete, SMALL);
    type_text(&mut state, "no");
    assert!(text(&state, WIDE).contains("including unselected files"));
    assert!(text(&state, Size::new(40, 8)).contains("Delete entire site manifest?"));
    assert!(text(&state, WIDE).contains("Type 'yes' to confirm"));
    state.key(Esc, SMALL);
    state.key(Backspace, SMALL);
    state.key(Enter, SMALL);
    type_text(&mut state, "yw");
    state.key(Backspace, SMALL);
    state.key(Char('E'), SMALL);
    assert!(matches!(state.key(Char('s'), SMALL), Action::Delete));
    state.mode = Mode::AuthMenu;
    assert!(text(&state, WIDE).contains("NostrBunker (nbunksec)"));
    assert!(text(&state, Size::new(56, 20)).contains("3 nbunksec"));
    state.key(Char('x'), SMALL);
    for (choice, label) in [
        ('1', "Enter hex private key:"),
        ('2', "Enter nsec:"),
        ('3', "Enter nbunksec:"),
    ] {
        state.key(Char(choice), SMALL);
        state.key(Enter, SMALL);
        type_text(&mut state, "ab1234");
        state.key(Backspace, SMALL);
        let frame = text(&state, WIDE);
        assert!(frame.contains(label));
        assert!(frame.contains("•••••"));
        assert!(!frame.contains("ab123"));
        state.key(Esc, SMALL);
    }
    state.key(Char('1'), SMALL);
    type_text(&mut state, "dummy");
    let Action::Authenticate(value) = state.key(Enter, SMALL) else {
        panic!("expected an auth request");
    };
    assert!(value.as_str() == "dummy");
    state.key(Esc, SMALL);
    assert_eq!(strip_ansi(&state.status), "Authentication cancelled");
}

#[tokio::test]
async fn keyboard_discards_releases_mouse_and_modifier_sequences_but_honors_cancel() {
    let input = [
        Input::FocusGained,
        Input::Key(KeyEvent::new_with_kind(
            Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        )),
        Input::Key(KeyEvent::new(Char('q'), KeyModifiers::ALT)),
        Input::Key(KeyEvent::new(Char('f'), KeyModifiers::CONTROL)),
        Input::Resize(0, 0),
        key(Down),
        Input::Key(KeyEvent::new(Char('c'), KeyModifiers::CONTROL)),
    ];
    let mut stream = stream::iter(input.map(Ok));
    let mut output = vec![];
    let mut terminal = Terminal::new(WIDE, &mut stream, &mut output);
    assert_eq!(terminal.next().await.unwrap(), None);
    assert_eq!(terminal.size.page_size(), 1);
    assert_eq!(terminal.next().await.unwrap(), Some(Down));
    assert_eq!(
        terminal
            .next()
            .await
            .unwrap_err()
            .downcast::<Exit>()
            .unwrap()
            .0,
        0
    );
    assert!(terminal.next().await.is_err());
    let mut tail = keys([Char('x'), Esc]);
    let mut terminal = Terminal::new(WIDE, &mut tail, &mut output);
    let result = terminal.wait("waiting", "", pending::<()>()).await;
    assert_eq!(result.unwrap_err().downcast::<Exit>().unwrap().0, 0);
    let mut broken = stream::iter([Err(io::Error::other("tty closed"))]);
    let mut terminal = Terminal::new(WIDE, &mut broken, &mut output);
    assert_eq!(terminal.next().await.unwrap_err().to_string(), "tty closed");
}

fn events(value: &str) -> impl Iterator<Item = KeyCode> + '_ {
    value.chars().map(Char)
}

fn secret() -> String {
    nostr::Keys::generate().secret_key().to_secret_hex()
}

async fn signed(signer: &auth::Signer, kind: u16, time: u64, tags: &[&[&str]]) -> Event {
    signer
        .sign(&Template {
            kind,
            created_at: time,
            tags: raw_tags(tags),
            content: String::new(),
        })
        .await
        .unwrap()
}

fn prompt_identity(key: &str) -> Identity {
    Identity {
        key: key.to_owned(),
        credential: Credential::Prompt,
    }
}

#[tokio::test]
async fn piped_browser_rejects_noninteractive_input_before_opening_the_screen() -> Result<()> {
    use std::{env, process::Command};

    // A child gives the browser real pipes even when cargo test is run in a terminal.
    const CHILD: &str = "NSYTE_TEST_PIPED_BROWSER";
    if env::var_os(CHILD).is_some() {
        assert!(!io::stdin().is_terminal() && !io::stdout().is_terminal());
        let error = run(&Args::parse_from(["browse"])?).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Error in browse mode: An interactive terminal is required."
        );
        return Ok(());
    }
    let home = tempfile::tempdir()?;
    let result = Command::new(env::current_exe()?)
        .args([
            "--exact",
            "browse::tests::piped_browser_rejects_noninteractive_input_before_opening_the_screen",
            "--nocapture",
        ])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("NSYTE_TEST_MODE", "true")
        .env("NSYTE_DISCOVERY_RELAYS", "")
        .env(CHILD, "1")
        .stdin(std::process::Stdio::piped())
        .output()?;
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"));
    assert!(!stdout.contains("\x1b[?1049h"));
    Ok(())
}

#[tokio::test]
async fn explicit_identity_prefers_pubkey_over_secret_and_defers_stored_login() {
    let dir = tempfile::tempdir().unwrap();
    let args = Args::parse_from(["browse"])
        .unwrap()
        .with("config", dir.path().join("config.json").to_string_lossy());
    let config = Config::default();
    assert!(Identity::initial(&args, &config).await.unwrap().is_none());
    let invalid = args.with("sec", "broken");
    let err = run(&invalid).await.unwrap_err();
    assert!(err.to_string().contains("Invalid secret format in --sec"));
    assert!(!err.to_string().contains("broken"));
    let private = secret();
    let signed = Identity::initial(&args.with("sec", &private), &config)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(signed.signer().await.unwrap().unwrap().pubkey(), signed.key);
    let public = args.with("pubkey", resolve::npub(&signed.key).unwrap());
    assert_eq!(
        run(&public)
            .await
            .unwrap_err()
            .downcast::<Exit>()
            .unwrap()
            .0,
        1
    );
    let identity = Identity::initial(&public, &config).await.unwrap().unwrap();
    assert!(identity.signer().await.unwrap().is_none());
    let config = Config {
        bunker_pubkey: Some(identity.key.clone()),
        ..config
    };
    for request in [&args, &public] {
        let identity = Identity::initial(request, &config).await.unwrap().unwrap();
        assert_eq!(identity.key, signed.key);
        assert!(matches!(identity.credential, Credential::Stored));
    }
    let private = secret();
    let identity = Identity::initial(&public.with("sec", private), &config)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(identity.key, signed.key);
    assert_ne!(
        identity.signer().await.unwrap().unwrap().pubkey(),
        signed.key
    );
}

#[tokio::test]
async fn identity_labels_and_padded_highlight_match_the_original_80_by_20_menu() {
    let mut out = vec![];
    let mut input = keys([Char('q')]);
    let mut terminal = Terminal::new(Size::new(80, 20), &mut input, &mut out);
    assert!(menu::identity(&mut terminal, &[], None).await.is_err());
    let mut vt = vt100::Parser::new(20, 80, 0);
    vt.process(&out);
    let contents = vt.screen().contents();
    let rows: Vec<_> = contents.lines().collect();
    for (row, column, label) in [
        (3, 33, "nsyte browse"),
        (5, 22, "Select a nostr identity to browse:"),
        (7, 30, "Enter npub manually"),
        (8, 19, "────────────────────────────────────────"),
        (9, 26, "Generate a new private key"),
        (10, 25, "Use an existing private key"),
        (11, 28, "Connect to NSEC bunker"),
        (17, 21, "↑/↓ Navigate • ENTER Select • q Quit"),
    ] {
        assert_eq!(rows[row].find(label), Some(column), "{label}");
    }
}

#[tokio::test]
async fn identity_menu_skips_dividers_tracks_current_identity_and_validates_manual_input() {
    let first = "ab".repeat(32);
    let second = "cd".repeat(32);
    let stored = [first.clone(), second.clone()];
    let mut out = vec![];
    let mut input = keys([Up, Up, Down, Enter]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let chosen = menu::identity(&mut terminal, &stored, Some(&second))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chosen.key, second);
    assert!(matches!(chosen.credential, Credential::Stored));
    let frame = String::from_utf8_lossy(&out);
    assert!(frame.contains("Select a nostr identity to browse:"));
    assert!(frame.contains('✓'));
    let npub = resolve::npub(&first).unwrap();
    let mut input = keys(
        [Down, Down, Enter, Char('x'), Backspace, Enter]
            .into_iter()
            .chain(events(&npub))
            .chain([Enter]),
    );
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let chosen = menu::identity(&mut terminal, &stored, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chosen.key, first);
    assert!(matches!(chosen.credential, Credential::Prompt));
    assert!(String::from_utf8_lossy(&out).contains("Invalid npub format"));
    let mut input = keys([Enter, Left, Esc, Down, Down, Down, Down, Enter]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    assert!(
        menu::identity(&mut terminal, &[], None)
            .await
            .unwrap()
            .is_none()
    );
    let mut input = keys([Char('x'), Char('q')]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let error = menu::identity(&mut terminal, &[], None)
        .await
        .err()
        .unwrap();
    assert_eq!(error.downcast::<Exit>().unwrap().0, 0);
}

#[tokio::test]
async fn existing_key_entry_is_always_hidden_and_generated_keys_require_acknowledgement() {
    let private = secret();
    let mut input = keys(
        [Down, Down, Enter, Char('x'), Enter]
            .into_iter()
            .chain(events("nsec1badchecksum"))
            .chain([Enter, Char(' '), Char('é')])
            .chain(events(&private))
            .chain([Enter]),
    );
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let result = menu::identity(&mut terminal, &[], None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result.key,
        auth::from_secret(&private).await.unwrap().pubkey()
    );
    let frame = String::from_utf8_lossy(&out);
    assert!(frame.contains("Invalid private key"));
    assert!(!frame.contains("nsec1badchecksum"));
    assert!(!frame.contains(&private));
    let mut vt = vt100::Parser::new(WIDE.rows as _, WIDE.cols as _, 0);
    vt.process(&out);
    // A masked character takes one column even though its UTF-8 encoding is longer.
    assert_eq!(
        vt.screen().cursor_position(),
        (
            (WIDE.rows / 2) as _,
            ((WIDE.cols + private.len()) / 2 - 1) as _
        )
    );
    let mut input = stream::iter(
        [
            key(Down),
            key(Enter),
            Input::Resize(8, 3),
            key(Enter),
            Input::Resize(35, 18),
            key(Esc),
            key(Down),
            key(Enter),
            key(Enter),
        ]
        .map(Ok),
    );
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let result = menu::identity(&mut terminal, &[], None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.key.len(), 64);
    let frame = String::from_utf8_lossy(&out);
    assert!(frame.contains("Generated new private key"));
    assert!(frame.contains("Enlar"));
    assert!(frame.contains("nsec: "));
    assert!(frame.contains("npub: "));
    out.fill(0);
}

fn seen(event: Event, relay: &str) -> Seen {
    Seen {
        event,
        relays: vec![relay.to_owned()],
    }
}

#[test]
fn files_merge_by_newest_manifest_clamping_future_times_and_preserving_sources() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".nsyte-ignore"), "draft/*\n").unwrap();
    let rules = IgnoreRules::read(dir.path());
    let event = |time, tags: &[&[&str]]| Event {
        created_at: time,
        tags: raw_tags(tags),
        ..Default::default()
    };
    let files = loader::merge(
        vec![
            seen(
                event(
                    10,
                    &[
                        &["path", "/a", "v1"],
                        &["path", "/draft/a", "h"],
                        &["path", "/a", "v1"],
                        &["path", "/short"],
                        &["path", "", "h"],
                        &["server", "/a", "v2"],
                    ],
                ),
                "old",
            ),
            seen(
                event(100, &[&["path", "/a", "v2"], &["path", "/c", "h"]]),
                "new",
            ),
            seen(
                event(101, &[&["path", "/a", "future"], &["path", "/b", ""]]),
                "future",
            ),
        ],
        &rules,
        50,
    );
    assert_eq!(files.len(), 3);
    assert_eq!(files[0].hash, "v2");
    assert_eq!(files[0].relays, ["new", "future"]);
    assert!(Arc::ptr_eq(&files[0].event, &files[1].event));
    assert!(files[2].ignored);
    assert_eq!(files[2].relays, ["old"]);
}

#[tokio::test]
async fn site_discovery_and_resync_request_named_and_root_views_independently() {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let older = signed(&signer, ROOT_KIND, 1, &[&["path", "/a", "old"]]).await;
    let root = signed(
        &signer,
        ROOT_KIND,
        2,
        &[&["path", "/a", "new"], &["path", "/b", "h"]],
    )
    .await;
    let named = signed(
        &signer,
        NAMED_KIND,
        3,
        &[
            &["d", "blog"],
            &["title", "My Blog"],
            &["path", "/blog", "abc"],
            &["server", "https://s.example"],
            &["server", "https://s.example"],
        ],
    )
    .await;
    let other = signed(&signer, NAMED_KIND, 4, &[&["d", "news"]]).await;
    let mock = MockRelay::start(vec![older, root, named, other]).await;
    let mut relays = mock.relays();
    let mut input = stream::pending();
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let sites = loader::sites(&mut terminal, &mut relays, signer.pubkey())
        .await
        .unwrap();
    assert_eq!(sites.len(), 3);
    assert_eq!(sites[0].title, "Root Site");
    assert_eq!(sites[0].count, 2);
    assert_eq!(sites[1].title, "news");
    assert_eq!(sites[2].title, "My Blog");
    assert_eq!(sites[2].servers, ["https://s.example"]);
    let temp = tempfile::tempdir().unwrap();
    let rules = IgnoreRules::read(temp.path());
    let files = loader::files(&mut terminal, &relays, signer.pubkey(), &sites[0], &rules)
        .await
        .unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].hash, "new");
    let named = loader::files(&mut terminal, &relays, signer.pubkey(), &sites[2], &rules)
        .await
        .unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].path, "/blog");
    assert!(
        mock.frames()
            .iter()
            .any(|frame| frame[0] == "REQ" && frame[2]["#d"] == json!(["blog"]))
    );
    let output = String::from_utf8_lossy(&out);
    assert!(output.contains("Fetching sites..."));
    assert!(output.contains("Loading files from relays..."));
    assert!(output.contains("2 unique files found"));
    let mut input = keys([Down, Down, Down, Up, Enter]);
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    assert_eq!(
        menu::site(&mut terminal, &sites).await.unwrap().title,
        "news"
    );
    assert_eq!(
        menu::site(&mut terminal, &sites[..1]).await.unwrap().title,
        "Root Site"
    );
    assert!(String::from_utf8_lossy(&out).contains("Select Site to Browse"));
    relay::close().await;
}

struct BlobServer {
    url: String,
    deletes: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<io::Result<()>>,
}

impl BlobServer {
    async fn start(delete_status: StatusCode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let deletes = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&deletes);
        let app = Router::new().route(
            "/{hash}",
            head(
                |axum::extract::Path(hash): axum::extract::Path<String>| async move {
                    if hash.starts_with("02") {
                        StatusCode::NOT_FOUND
                    } else {
                        StatusCode::OK
                    }
                },
            )
            .delete(
                move |axum::extract::Path(hash): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap| async move {
                    if !headers
                        .get("authorization")
                        .is_some_and(|v| v.as_bytes().starts_with(b"Nostr "))
                    {
                        return StatusCode::UNAUTHORIZED;
                    }
                    log.lock().unwrap().push(hash);
                    delete_status
                },
            ),
        );
        let task = tokio::spawn(axum::serve(listener, app).into_future());
        Self { url, deletes, task }
    }
}

impl Drop for BlobServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn server_discovery_failure_does_not_replace_an_active_deletion_status() {
    let mut state = fixture();
    let (tx, mut rx) = mpsc::channel(1);
    let relays = ["file:///invalid".to_owned()];
    let author = state.current().unwrap().event.pubkey.clone();
    Checks::new(&state, WIDE)
        .run(&relays, &author, &[], tx)
        .await;
    state.deleting.insert(state.current().unwrap().path.clone());
    state.status = ui::yellow("Deleting 1 file...");
    rx.recv().await.unwrap().apply(&mut state, true);
    assert!(state.servers.is_empty());
    assert_eq!(strip_ansi(&state.status), "Deleting 1 file...");
    assert!(rx.recv().await.is_none());
    relay::close().await;
}

#[tokio::test]
async fn checks_prioritize_page_then_fallback_to_kind_10063_and_skip_unavailable_blobs() {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let server = BlobServer::start(StatusCode::OK).await;
    let list = signed(&signer, 10063, 1, &[&["server", &server.url]]).await;
    let mock = MockRelay::start(vec![list]).await;
    let mut state = fixture();
    state.key(End, SMALL);
    let mut names = vec![];
    let (tx, mut rx) = mpsc::channel(10);
    Checks::new(&state, SMALL)
        .run(&mock.relays(), signer.pubkey(), &[], tx)
        .await;
    while let Some(probe) = rx.recv().await {
        if let loader::Probe::Checked { path, .. } = &probe {
            names.push(path.clone());
        }
        probe.apply(&mut state, true);
        if names.len() == 1 {
            assert_eq!(strip_ansi(&state.status), "Checking visible files... 1/2");
        }
    }
    names[..2].sort();
    assert_eq!(names[..2], ["/b/main.js", "/index.html"]);
    assert_eq!(names.len(), 5);
    assert_eq!(strip_ansi(&state.status), "Ready");
    assert_eq!(state.servers, std::slice::from_ref(&server.url));
    assert!(state.files[2].servers.is_empty());
    assert_eq!(state.files[0].servers, std::slice::from_ref(&server.url));
    let previous = mock.frames().len();
    let (tx, mut rx) = mpsc::channel(10);
    Checks::new(&state, WIDE)
        .run(&mock.relays(), signer.pubkey(), &state.servers, tx)
        .await;
    assert!(rx.try_recv().is_ok());
    assert_eq!(previous, mock.frames().len());
    state.files.clear();
    state.rebuild();
    while let Ok(probe) = rx.try_recv() {
        probe.apply(&mut state, true);
    }
    let (tx, mut rx) = mpsc::channel(1);
    Checks::new(&state, WIDE)
        .run(&[], signer.pubkey(), &[], tx)
        .await;
    rx.recv().await.unwrap().apply(&mut state, true);
    assert_eq!(strip_ansi(&state.status), "Ready (no blossom servers)");
    relay::close().await;
}

async fn deletion_fixture() -> (auth::Signer, Event, File) {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let hash = "ab".repeat(32);
    let manifest = signed(
        &signer,
        ROOT_KIND,
        1500,
        &[&["path", "/a", &hash], &["path", "/b", &hash]],
    )
    .await;
    let file = File {
        path: "/a".into(),
        hash,
        event: Arc::new(manifest.clone()),
        ignored: false,
        relays: vec![],
        servers: vec![],
    };
    (signer, manifest, file)
}

async fn outcome(files: Vec<File>, signer: &auth::Signer) -> State {
    let mut state = State::new(
        files.clone(),
        resolve::npub(signer.pubkey()).unwrap(),
        "Root Site".into(),
        false,
    );
    state.selected = files.iter().map(|f| f.path.clone()).collect();
    state.deleting = state.selected.clone();
    let (tx, _rx) = watch::channel(String::new());
    let report = delete::execute(files, signer.clone(), tx).await.unwrap();
    report.apply(&mut state);
    assert!(state.deleting.is_empty());
    state
}

#[tokio::test]
async fn verified_deletion_deduplicates_blobs_targets_only_selected_manifest_ids_and_removes_rows()
{
    let (signer, manifest, mut file) = deletion_fixture().await;
    let relay = MockRelay::start(vec![]).await;
    let server = BlobServer::start(StatusCode::OK).await;
    file.relays = relay.relays();
    file.servers = vec![server.url.clone()];
    let mut other = file.clone();
    other.path = "/b".into();
    let state = outcome(vec![file.clone(), other], &signer).await;
    assert!(state.files.is_empty() && state.selected.is_empty() && state.rows.is_empty());
    assert_eq!(strip_ansi(&state.status), "Verified: 2 removed");
    assert_eq!(server.deletes.lock().unwrap().as_slice(), [file.hash]);
    let received = relay.published();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].kind, 5);
    assert!(relay::verify(&received[0]));
    assert_eq!(received[0].values("e"), std::slice::from_ref(&manifest.id));
    assert_eq!(received[0].tag("client"), Some("nsyte"));
    assert!(received[0].tag("a").is_none());
    assert!(relay.frames().iter().any(|frame| frame[0] == "REQ"
        && frame[2]["ids"] == json!([manifest.id])
        && frame[2]["kinds"].is_null()));
    relay::close().await;
}

#[tokio::test]
async fn rejected_deletions_show_specific_failure_and_never_erase_local_rows() {
    let (signer, _, mut file) = deletion_fixture().await;
    let (tx, _rx) = watch::channel(String::new());
    assert!(
        delete::execute(vec![], signer.clone(), tx.clone())
            .await
            .is_err()
    );
    assert!(
        delete::execute(vec![file.clone()], signer.clone(), tx.clone())
            .await
            .is_err()
    );
    let rejected = MockRelay::start(vec![]).await;
    rejected.reject("blocked: policy");
    file.relays = rejected.relays();
    let stranger = auth::from_secret(&secret()).await.unwrap();
    assert!(
        delete::execute(vec![file.clone()], stranger, tx)
            .await
            .is_err()
    );
    assert!(rejected.published().is_empty());
    let state = outcome(vec![file.clone()], &signer).await;
    let failure = strip_ansi(&state.status);
    assert!(failure.contains("Delete failed: All 1 relay rejected deletion of 1 file"));
    assert!(failure.contains("blocked: policy"));
    assert_eq!(state.files.len(), 1);
    let server = BlobServer::start(StatusCode::OK).await;
    file.servers = vec![server.url.clone()];
    let state = outcome(vec![file], &signer).await;
    assert!(
        strip_ansi(&state.status).contains("Blossom deletion succeeded but relay deletion failed")
    );
    relay::close().await;
}

#[tokio::test]
async fn accepted_does_not_imply_deleted_and_partial_failures_remain_visible() {
    let (signer, manifest, mut file) = deletion_fixture().await;
    let still = MockRelay::start(vec![manifest]).await;
    let gone = MockRelay::start(vec![]).await;
    let denied = BlobServer::start(StatusCode::FORBIDDEN).await;
    file.relays = still.relays();
    let mut partial = file.clone();
    partial.relays.push(gone.url());
    let mut failed_blob = file.clone();
    failed_blob.relays = gone.relays();
    failed_blob.servers.push(denied.url.clone());
    let (all, some, blobs) = tokio::join!(
        outcome(vec![file], &signer),
        outcome(vec![partial], &signer),
        outcome(vec![failed_blob], &signer)
    );
    assert_eq!(all.files.len(), 1);
    assert!(strip_ansi(&all.status).contains("still exist on all relays"));
    assert_eq!(some.files.len(), 1);
    assert!(strip_ansi(&some.status).contains("still on some relays"));
    assert!(blobs.files.is_empty());
    assert!(strip_ansi(&blobs.status).contains(&denied.url));
    relay::close().await;
}

/// A terminal that sends the next group of keyboard events only when a specific
/// frame has actually been painted. No time-based sleeps or input races.
struct Script {
    parser: vt100::Parser,
    steps: std::collections::VecDeque<(&'static str, Vec<KeyCode>)>,
    events: mpsc::UnboundedSender<io::Result<Input>>,
}

impl Script {
    fn new(
        steps: Vec<(&'static str, Vec<KeyCode>)>,
    ) -> (
        Self,
        impl futures_util::Stream<Item = io::Result<Input>> + Unpin,
    ) {
        let (events, mut rx) = mpsc::unbounded_channel();
        let script = Self {
            parser: vt100::Parser::new(WIDE.rows as _, WIDE.cols as _, 0),
            steps: steps.into(),
            events,
        };
        (script, stream::poll_fn(move |cx| rx.poll_recv(cx)))
    }

    fn assert_complete(&self) {
        assert!(
            self.steps.is_empty(),
            "missed frame {:?}",
            self.steps.front().map(|(label, _)| label)
        );
    }
}

impl io::Write for Script {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.parser.process(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some((label, _)) = self.steps.front()
            && self.parser.screen().contents().contains(label)
        {
            let (_, keys) = self.steps.pop_front().unwrap();
            for code in keys {
                self.events.send(Ok(key(code))).unwrap();
            }
        }
        Ok(())
    }
}

async fn test_accounts() -> Result<Vec<String>> {
    Ok(vec!["ef".repeat(32)])
}

fn root_site() -> Site {
    Site {
        name: None,
        title: "Root Site".into(),
        count: 1,
        servers: vec![],
    }
}

#[tokio::test]
async fn empty_and_multi_site_sessions_support_back_and_identity_switch_without_credentials() {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let relay = MockRelay::start(vec![]).await;
    let mut input = stream::pending();
    let mut out = vec![];
    let mut terminal = Terminal::new(WIDE, &mut input, &mut out);
    let account = || Some(prompt_identity(signer.pubkey()));
    let empty = session(&mut terminal, account(), relay.relays(), test_accounts)
        .await
        .unwrap();
    assert_eq!(empty.as_deref(), Some("No sites found for this user."));
    relay.replace(vec![signed(&signer, ROOT_KIND, 1, &[]).await]);
    let empty = session(&mut terminal, account(), relay.relays(), test_accounts)
        .await
        .unwrap();
    assert_eq!(empty.as_deref(), Some("No files found in Root Site."));
    relay.replace(vec![
        signed(&signer, ROOT_KIND, 2, &[&["path", "/a", "123"]]).await,
        signed(
            &signer,
            NAMED_KIND,
            3,
            &[&["d", "blog"], &["path", "/b", "456"]],
        )
        .await,
    ]);
    let (mut output, mut input) = Script::new(vec![
        ("Select Site to Browse", vec![Enter]),
        ("a [123]", vec![Char('q')]),
        ("Select Site to Browse", vec![Down, Enter]),
        ("b [456]", vec![Char('i')]),
        (
            "Select a nostr identity",
            vec![Down, Down, Down, Down, Enter],
        ),
    ]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut output);
    let message = timeout(
        Duration::from_secs(8),
        session(&mut terminal, account(), relay.relays(), test_accounts),
    )
    .await
    .unwrap()
    .unwrap();
    output.assert_complete();
    assert!(message.unwrap().contains("bunker connect"));
    let (mut output, mut input) = Script::new(vec![("Select a nostr identity", vec![Enter])]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut output);
    let message = session(&mut terminal, None, vec![], test_accounts)
        .await
        .unwrap();
    assert_eq!(message.as_deref(), Some("No sites found for this user."));
    relay::close().await;
}

#[tokio::test]
async fn a_valid_key_for_another_owner_cannot_authorize_deletion() {
    let (owner, _, mut file) = deletion_fixture().await;
    let relay = MockRelay::start(vec![]).await;
    file.relays = relay.relays();
    let mut state = State::new(
        vec![file],
        resolve::npub(owner.pubkey()).unwrap(),
        "Root Site".into(),
        false,
    );
    let other = secret();
    let (mut script, mut input) = Script::new(vec![
        ("Ready (no blossom servers)", vec![Delete]),
        ("including unselected files", events("yes").collect()),
        (
            "Authentication required for deletion",
            std::iter::once(Char('1'))
                .chain(events(&other))
                .chain([Enter])
                .collect(),
        ),
        ("check the key and site owner", vec![Esc, Char('q')]),
    ]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut script);
    let result = timeout(
        Duration::from_secs(8),
        view(
            &mut terminal,
            &mut state,
            &prompt_identity(owner.pubkey()),
            &relay.relays(),
            &root_site(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    script.assert_complete();
    assert_eq!(result, ViewExit::Back);
    assert_eq!(state.files.len(), 1);
    assert!(relay.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn browse_authentication_retry_and_delete_keep_navigation_responsive() {
    let private = secret();
    let signer = auth::from_secret(&private).await.unwrap();
    let manifest = signed(
        &signer,
        ROOT_KIND,
        1000,
        &[
            &["path", "/index.html", "abcdef"],
            &["path", "/style.css", "123456"],
        ],
    )
    .await;
    let relay = MockRelay::start(vec![manifest]).await;
    let (mut script, mut input) = Script::new(vec![
        ("Ready (no blossom servers)", vec![Enter]),
        (
            "Any key Back to list",
            vec![Esc, Char(' '), Down, Char(' '), Delete],
        ),
        ("including unselected files", events("yes").collect()),
        (
            "Authentication required for deletion",
            vec![Char('1'), Char('x'), Enter],
        ),
        (
            "check the key and site owner",
            std::iter::once(Char('1'))
                .chain(events(&private))
                .chain([Enter])
                .collect(),
        ),
        ("including unselected files", events("Yes").collect()),
        // Keep this session alive until the verified result arrives. A
        // duplicate delete, identity switch or quit must not interrupt it.
        ("Deleting 2 files...", vec![Char('q'), Char('i'), Delete]),
        ("Verifying...", vec![Enter]),
        ("Any key Back to list", vec![Esc]),
        ("2 files still exist on all relays", vec![Char('q')]),
    ]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut script);
    let result = timeout(
        Duration::from_secs(10),
        session(
            &mut terminal,
            Some(prompt_identity(signer.pubkey())),
            relay.relays(),
            test_accounts,
        ),
    )
    .await;
    script.assert_complete();
    assert!(result.unwrap().unwrap().is_none());
    assert_eq!(relay.published().len(), 1);
    relay::close().await;
}

#[tokio::test(start_paused = true)]
async fn failed_delete_releases_pending_rows_and_resets_the_footer() {
    let (signer, _, file) = deletion_fixture().await;
    let mut state = State::new(
        vec![file],
        resolve::npub(signer.pubkey()).unwrap(),
        "Root Site".into(),
        false,
    );
    let identity = Identity {
        key: signer.pubkey().into(),
        credential: Credential::Ready(signer),
    };
    let (mut script, mut input) = Script::new(vec![
        (
            "Ready (no blossom servers)",
            vec![Backspace, Char('y'), Char('e'), Char('s')],
        ),
        ("Delete failed: No relays", vec![]),
        ("Ready", vec![Char('q')]),
    ]);
    let mut terminal = Terminal::new(WIDE, &mut input, &mut script);
    let result = timeout(
        Duration::from_secs(20),
        view(&mut terminal, &mut state, &identity, &[], &root_site()),
    )
    .await
    .unwrap()
    .unwrap();
    script.assert_complete();
    assert_eq!(result, ViewExit::Back);
    assert!(state.deleting.is_empty());
    assert_eq!(strip_ansi(&state.status), "Ready");
}

#[test]
fn short_status_rows_and_disappearing_detail_items_do_not_leave_a_stale_mode() {
    let mut state = fixture();
    state.npub = "short".into();
    assert!(text(&state, WIDE).contains("[short]"));
    state.mode = Mode::AuthMenu;
    state.status = "A".repeat(100);
    assert!(text(&state, SMALL).contains("3 nbunksec"));
    state.mode = Mode::Detail;
    assert!(!text(&state, SMALL).contains("Event JSON:"));
    state.files.clear();
    state.rebuild();
    assert!(matches!(state.mode, Mode::List));
    let empty = text(&state, WIDE);
    assert!(empty.contains("[/]"));
    assert!(!empty.contains("┐"));
}

#[tokio::test]
async fn prompted_sessions_are_reused_and_stored_bunkers_are_resolved_on_demand() {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let config = Config {
        bunker_pubkey: Some(signer.pubkey().into()),
        ..Default::default()
    };
    let args = Args::parse_from(["browse"]).unwrap();
    let stored = Identity::initial(&args, &config).await.unwrap().unwrap();
    async fn lookup(key: &str) -> Result<Option<String>> {
        Ok(if key.is_empty() { None } else { Some(secret()) })
    }
    let missing = Identity {
        key: String::new(),
        credential: Credential::Stored,
    };
    assert!(missing.signer_with(lookup).await.unwrap().is_none());
    assert!(stored.signer_with(lookup).await.unwrap().is_some());
    let public = prompt_identity(signer.pubkey());
    assert!(public.signer_with(lookup).await.unwrap().is_none());
    let supplied = Identity {
        key: signer.pubkey().into(),
        credential: Credential::Supplied(zeroize::Zeroizing::new(secret())),
    };
    assert!(supplied.signer_with(lookup).await.unwrap().is_some());
    for request in [args.clone(), args.with("pubkey", signer.pubkey())] {
        let identity = Identity::resolve(&request, &config, Some((secret(), Some(signer.clone()))))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            identity
                .signer_with(lookup)
                .await
                .unwrap()
                .unwrap()
                .pubkey(),
            signer.pubkey()
        );
    }
}

#[tokio::test]
async fn closing_the_view_before_server_discovery_prevents_head_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let servers = [format!("http://{}", listener.local_addr().unwrap())];
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let checks = Checks::new(&fixture(), WIDE);
    tokio::select! {
        _ = checks.run(&[], "", &servers, tx) => {}
        _ = listener.accept() => panic!("a closed view still contacted the server"),
    }
}

#[tokio::test]
async fn cancelled_probe_receiver_stops_pending_work() {
    let server = BlobServer::start(StatusCode::OK).await;
    let (tx, mut rx) = mpsc::channel(1);
    let list = [server.url.clone()];
    let probes = Checks::new(&fixture(), WIDE).run(&[], "", &list, tx);
    let cancel = async move {
        rx.recv().await.unwrap();
        drop(rx);
    };
    tokio::join!(probes, cancel);
}

#[test]
fn canonically_equivalent_paths_remain_distinct_during_availability_updates() {
    let dir = tempfile::tempdir().unwrap();
    let rules = IgnoreRules::read(dir.path());
    let event = Event {
        tags: raw_tags(&[
            &["path", "/é", "composed"],
            &["path", "/e\u{301}", "decomposed"],
        ]),
        ..Default::default()
    };
    let files = loader::merge(vec![seen(event, "ws://example.test")], &rules, 10);
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].hash, "decomposed");
    let mut state = State::new(files, "npub".into(), "Example".into(), false);
    state.status = "Delete failed".into();
    loader::Probe::Checked {
        path: "/é".into(),
        available: vec!["https://example.test".into()],
        checked: 1,
        total: 2,
    }
    .apply(&mut state, false);
    assert_eq!(state.status, "Delete failed");
    assert!(state.files[0].servers.is_empty());
    assert_eq!(state.files[1].servers, ["https://example.test"]);
}

#[tokio::test]
async fn closing_the_screen_during_sync_stops_the_session_and_propagates_an_io_error() {
    struct ClosedAt(&'static str);
    impl io::Write for ClosedAt {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if String::from_utf8_lossy(data).contains(self.0) {
                return Err(io::Error::other("terminal closed"));
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let signer = auth::from_secret(&secret()).await.unwrap();
    let root = signed(&signer, ROOT_KIND, 2, &[&["path", "/hello", "abc"]]).await;
    let relay = MockRelay::start(vec![root]).await;
    for marker in [
        "Processing sites...",
        "Processing files...",
        "Deduplicating files...",
        "Extracting server list...",
        "unique files found",
        "Building file tree...",
    ] {
        let mut input = stream::pending();
        let mut output = ClosedAt(marker);
        let mut terminal = Terminal::new(WIDE, &mut input, &mut output);
        let error = timeout(
            Duration::from_secs(8),
            session(
                &mut terminal,
                Some(prompt_identity(signer.pubkey())),
                relay.relays(),
                test_accounts,
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(error.to_string(), "terminal closed");
    }
    relay::close().await;
}

#[tokio::test]
async fn a_path_without_relay_provenance_keeps_its_shared_manifest_visible() {
    let (signer, _, mut file) = deletion_fixture().await;
    let responding = MockRelay::start(vec![]).await;
    let mut cached = file.clone();
    cached.path = "/b".into();
    file.relays = responding.relays();
    let state = outcome(vec![file, cached], &signer).await;
    assert_eq!(state.files.len(), 2);
    assert_eq!(state.selected.len(), 2);
    assert_eq!(
        strip_ansi(&state.status),
        "Could not verify deletion of 1 file"
    );
    relay::close().await;
}

#[tokio::test]
async fn an_unreachable_source_does_not_count_as_verified_deletion_of_a_shared_manifest() {
    let (signer, _, mut file) = deletion_fixture().await;
    let responding = MockRelay::start(vec![]).await;
    file.relays = responding.relays();
    let mut unknown = file.clone();
    unknown.path = "/b".into();
    unknown.relays = vec!["file:///invalid".to_owned()];
    let state = outcome(vec![file, unknown], &signer).await;
    assert_eq!(state.files.len(), 2);
    assert!(strip_ansi(&state.status).contains("Could not verify deletion"));
    relay::close().await;
}

#[tokio::test]
async fn a_stalled_blossom_deletion_is_bounded_even_if_the_server_accepts_the_request() {
    let (signer, _, mut file) = deletion_fixture().await;
    let relay = MockRelay::start(vec![]).await;
    relay.reject("rejected");
    file.relays = relay.relays();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    file.servers = vec![format!("http://{}", listener.local_addr().unwrap())];
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = Arc::clone(&started);
    let server = Router::new().route(
        "/{hash}",
        axum::routing::delete(move || async move {
            notify.notify_one();
            pending::<StatusCode>().await
        }),
    );
    let task = tokio::spawn(axum::serve(listener, server).into_future());
    let advance = async {
        timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
    };
    let (state, ()) = tokio::join!(outcome(vec![file], &signer), advance);
    assert!(strip_ansi(&state.status).contains("Timeout after 30 seconds"));
    task.abort();
    relay::close().await;
}
