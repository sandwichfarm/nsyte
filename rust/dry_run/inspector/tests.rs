use super::*;
use crate::{Args, Template};
use crossterm::event::{KeyCode::*, KeyEvent};

fn tags<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.map(String::from).to_vec()
}

fn site() -> Template {
    Template {
        kind: 35128,
        created_at: 1700000000,
        tags: vec![
            tags(["relay", "wss://one"]),
            tags(["path", "/index.html", "abcdef0123456789abcdef0123456789"]),
            tags(["client", "nsyte"]),
            tags(["path", "/style.css", "abc"]),
            tags(["d", "site"]),
            tags(["server", "https://server"]),
            tags(["relay", "wss://two"]),
        ],
        content: String::new(),
    }
}

fn press(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn redraw(inspector: &mut Inspector<'_>, code: KeyCode) {
    assert!(matches!(inspector.handle(press(code)), Action::Redraw));
}

fn screen(inspector: &Inspector<'_>, cols: u16, rows: u16) -> String {
    let mut bytes = vec![];
    inspector
        .render(&mut bytes, cols.into(), rows.into())
        .unwrap();
    let mut terminal = vt100::Parser::new(rows, cols, 0);
    terminal.process(&bytes);
    terminal.screen().contents()
}

#[test]
fn groups_keep_input_tag_order_and_prioritize_nostr_keys() {
    let mut input = vec![vec![], tags(["z"]), tags(["aa"])];
    input.extend(PRIORITY.iter().rev().map(|name| tags([name, "one"])));
    input.push(tags(["path", "two"]));
    let groups = group_tags(&input);
    let mut names = PRIORITY.to_vec();
    names.extend(["aa", "z"]);
    assert_eq!(groups.iter().map(|g| g.name).collect::<Vec<_>>(), names);
    assert_eq!(groups[1].tags.len(), 2);
    assert_eq!(groups[1].tags[0][1], "one");
    assert_eq!(groups[1].tags[1][1], "two");
    assert!(groups.iter().all(|g| !g.expanded));
    assert!(group_tags(&[]).is_empty());
}

#[test]
fn group_labels_describe_singular_and_plural_tags() {
    for (name, one, many) in [
        ("path", "1 file hash", "2 file hashes"),
        ("server", "1 server", "2 servers"),
        ("relay", "1 relay", "2 relays"),
        ("k", "1 kind", "2 kinds"),
        ("web", "1 handler", "2 handlers"),
        ("title", "1", "2"),
    ] {
        let tag = tags([name]);
        let mut group = Group {
            name,
            tags: vec![&tag],
            expanded: false,
        };
        assert_eq!(ui::strip_ansi(&group.label()), format!("▸ {name} ({one})"));
        group.expanded = true;
        group.tags.push(&tag);
        assert_eq!(ui::strip_ansi(&group.label()), format!("▾ {name} ({many})"));
    }
}

#[test]
fn tag_values_shorten_hashes_and_escape_terminal_controls() {
    let plain = |tag: &[String], width| ui::strip_ansi(&format_tag(tag, width));
    assert_eq!(plain(&[], 0), "");
    assert_eq!(plain(&tags(["empty"]), 0), "");
    assert_eq!(
        plain(&tags(["path", "/index.html", "0123456789abcdef"]), 40),
        "/index.html → 0123456789abcdef"
    );
    assert_eq!(
        plain(&tags(["path", "/index.html", "0123456789abcdef0"]), 40),
        "/index.html → 01234567...9abcdef0"
    );
    assert_eq!(plain(&tags(["server", "https://abc"]), 4), "https://abc");
    assert_eq!(plain(&tags(["web", "url", "nevent"]), 20), "url, nevent");
    assert_eq!(plain(&tags(["web", "url", "nevent"]), 6), "url...");
    assert_eq!(plain(&tags(["web", "url", "nevent"]), 1), "...");
    assert_eq!(plain(&tags(["web", "🌻🌻🌻", "nevent"]), 7), "🌻🌻...");
    assert_eq!(
        plain(&tags(["title", "line\n\x1b[2J中文"]), 20),
        "line��[2J中文"
    );
}

#[test]
fn navigation_is_bounded_and_back_resets_tag_selection() {
    let site = site();
    let profile = Template {
        content: "🌻".into(),
        ..Template::default()
    };
    let args = Args::default();
    let events = [
        Preview::new(&args, &site, None),
        Preview::new(&args, &profile, None),
    ];
    let mut state = Inspector::new(&events);
    assert!(state.groups.is_none());
    assert_eq!(state.selected_event, 0);
    for key in [Up, Char('k')] {
        redraw(&mut state, key);
        assert_eq!(state.selected_event, 0);
    }
    for key in [Down, Char('j')] {
        redraw(&mut state, key);
        assert_eq!(state.selected_event, 1);
    }
    redraw(&mut state, Enter);
    for key in [Down, Up, Enter, Char('e'), Char('c')] {
        redraw(&mut state, key);
        assert_eq!(state.selected_group, 0);
        assert!(state.groups.as_ref().unwrap().is_empty());
    }
    assert!(screen(&state, 100, 24).contains("Kind: 0  |  Tags: 0  |  Content: 2 chars"));
    redraw(&mut state, Backspace);
    assert_eq!(state.selected_event, 1);
    redraw(&mut state, Char('k'));
    redraw(&mut state, Enter);
    for key in [Down, Char('k'), Char('j')] {
        redraw(&mut state, key);
    }
    assert_eq!(state.selected_group, 1);
    redraw(&mut state, Enter);
    assert!(state.groups.as_ref().unwrap()[1].expanded);
    redraw(&mut state, Enter);
    assert!(!state.groups.as_ref().unwrap()[1].expanded);
    redraw(&mut state, Char('e'));
    assert!(state.groups.as_ref().unwrap().iter().all(|g| g.expanded));
    redraw(&mut state, Char('c'));
    assert!(state.groups.as_ref().unwrap().iter().all(|g| !g.expanded));
    for _ in 0..10 {
        redraw(&mut state, Down);
    }
    assert_eq!(state.selected_group, 4);
    redraw(&mut state, Esc);
    assert!(state.groups.is_none());
    assert_eq!(state.selected_group, 0);
}

#[test]
fn unrelated_keys_and_release_events_do_not_change_state() {
    let mut state = Inspector::new(&[]);
    for key in [Char('e'), Char('c'), Char('x'), Left, Right, Backspace, Esc] {
        assert!(matches!(state.handle(press(key)), Action::Ignore));
    }
    let release = KeyEvent::new_with_kind(Char('q'), KeyModifiers::NONE, KeyEventKind::Release);
    assert!(matches!(state.handle(Event::Key(release)), Action::Ignore));
    assert!(matches!(state.handle(Event::FocusGained), Action::Ignore));
    assert!(matches!(
        state.handle(Event::Resize(72, 12)),
        Action::Redraw
    ));
    redraw(&mut state, Enter);
    assert!(state.groups.is_none());
    assert!(matches!(state.handle(press(Char('q'))), Action::Quit));
    assert!(matches!(
        state.handle(Event::Key(KeyEvent::new(Char('c'), KeyModifiers::CONTROL))),
        Action::Quit
    ));
}

#[test]
fn event_and_tag_tree_frames_match_terminal_rows() {
    let site = site();
    let handler = Template {
        kind: 31990,
        ..Template::default()
    };
    let args = Args::default();
    let events = [
        Preview::new(&args, &site, None),
        Preview::new(&args, &handler, None),
    ];
    let mut state = Inspector::new(&events);
    let list = screen(&state, 100, 24);
    let lines: Vec<_> = list.lines().collect();
    assert_eq!(lines[0], "[DRY RUN] Event Inspector");
    assert_eq!(lines[1], "─".repeat(60));
    assert_eq!(lines[2], "2 event(s) would be published:");
    assert_eq!(lines[4], "▸ Site Manifest (kind 35128) (7 tags)");
    assert_eq!(lines[5], "  App Handler (kind 31990) (0 tags)");
    assert_eq!(lines[22], "↑↓ navigate  Enter select  q quit");

    redraw(&mut state, Enter);
    redraw(&mut state, Down);
    redraw(&mut state, Char('e'));
    let tree = screen(&state, 100, 24);
    let lines: Vec<_> = tree.lines().collect();
    assert_eq!(lines[0], "[DRY RUN] Site Manifest (kind 35128)");
    assert_eq!(lines[2], "Kind: 35128  |  Tags: 7  |  Content: (empty)");
    assert_eq!(lines[4], "  ▾ d (1)");
    assert_eq!(lines[5], "    site");
    assert_eq!(lines[6], "▸ ▾ path (2 file hashes)");
    assert_eq!(lines[7], "    /index.html → abcdef01...23456789");
    assert_eq!(lines[8], "    /style.css → abc");
    assert_eq!(
        lines[22],
        "↑↓ navigate  Enter expand/collapse  e expand all  c collapse all  Esc back  q quit"
    );
}

#[test]
fn overflowing_groups_show_remaining_count_and_tiny_terminals_are_safe() {
    let mut site = site();
    site.tags = (0..20)
        .map(|i| tags(["path", &format!("/{i}"), "abc"]))
        .collect();
    site.tags.push(tags(["title", "hidden"]));
    let events = [Preview::new(&Args::default(), &site, None)];
    let mut state = Inspector::new(&events);
    redraw(&mut state, Enter);
    redraw(&mut state, Char('e'));
    let tree = screen(&state, 100, 16);
    assert!(tree.contains("    /3 → abc"));
    assert!(tree.contains("    ... and 16 more"));
    assert!(!tree.contains("    /4 → abc"));
    let mut bytes = vec![];
    state.render(&mut bytes, 0, 0).unwrap();
    assert!(!bytes.is_empty());
}

#[test]
fn inspector_prompt_handles_enter_eof_and_closed_output() {
    let mut buf = Vec::new();
    assert!(prompt(&mut buf, &mut &b"\n"[..]).unwrap());
    assert_eq!(
        ui::strip_ansi(&String::from_utf8(buf).unwrap()),
        "  Press Enter to open the event inspector, or Ctrl+C to exit...\n"
    );
    assert!(!prompt(&mut io::sink(), &mut io::empty()).unwrap());
    assert_eq!(
        prompt(&mut &mut [][..], &mut io::empty())
            .unwrap_err()
            .kind(),
        io::ErrorKind::WriteZero
    );
}

#[test]
fn disconnected_terminal_aborts_frame_writes() {
    let site = site();
    let events = [Preview::new(&Args::default(), &site, None)];
    let mut state = Inspector::new(&events);
    let verify = |state: &Inspector<'_>, markers: &[&str]| {
        let mut all = Vec::new();
        state.render(&mut all, 100, 14).unwrap();
        let frame = String::from_utf8(all).unwrap();
        for marker in markers {
            let n = frame.find(marker).unwrap();
            let mut partial = vec![0; n];
            let error = state
                .render(&mut partial.as_mut_slice(), 100, 14)
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::WriteZero);
            assert_eq!(partial, &frame.as_bytes()[..n]);
        }
    };
    verify(
        &state,
        &[
            "[DRY RUN]",
            "────",
            "event(s)",
            "Site Manifest",
            "(7 tags)",
            "q quit",
        ],
    );
    redraw(&mut state, Enter);
    redraw(&mut state, Down);
    redraw(&mut state, Enter);
    verify(
        &state,
        &["▾ path", "/index.html", "... and 1 more", "Esc back"],
    );
}

#[test]
fn raw_line_feed_selects_an_event_instead_of_moving_down() {
    let site = site();
    let profile = Template::default();
    let args = Args::default();
    let events = [
        Preview::new(&args, &site, None),
        Preview::new(&args, &profile, None),
    ];
    let mut state = Inspector::new(&events);
    let control = |c| Event::Key(KeyEvent::new(Char(c), KeyModifiers::CONTROL));
    assert!(matches!(state.handle(control('j')), Action::Redraw));
    assert_eq!(state.selected_event, 0);
    assert!(state.groups.is_some());
    assert!(matches!(state.handle(control('e')), Action::Ignore));
    assert!(matches!(state.handle(control('m')), Action::Redraw));
    assert!(state.groups.as_ref().unwrap()[0].expanded);
}

#[test]
fn footer_rows_do_not_count_as_hidden_tags_at_the_lower_edge() {
    let site = site();
    let events = [Preview::new(&Args::default(), &site, None)];
    let mut state = Inspector::new(&events);
    redraw(&mut state, Enter);
    redraw(&mut state, Enter);
    // The missing footer space does not add to the number of hidden tags.
    let tree = screen(&state, 100, 10);
    assert!(tree.contains("▾ d (1)"));
    assert!(tree.contains("    ... and 1 more"));
}
