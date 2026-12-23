use super::*;
use vt100::Color;

fn preview() -> (TempDir, Terminal) {
    let dir = project(json!({
        "title":"Field Notes",
        "description":"Trail reports",
        "relays":["ws://127.0.0.1:1"],
        "servers":[BLOSSOM],
        "publishRelayList":true,
        "publishServerList":true
    }));
    let site = dir.path().join("public");
    fs::create_dir(&site).unwrap();
    fs::write(site.join("index.html"), "<h1>Field Notes</h1>").unwrap();
    fs::write(site.join("style.css"), "body { color: forestgreen; }").unwrap();
    let mut tty = Terminal::start(
        dir.path(),
        &[
            "deploy",
            "public",
            "--dry-run",
            "--dry-run-output",
            "preview",
            "--prompt-sec",
            "--sec",
            relay::SEC,
        ],
    );
    tty.expect("Press Enter to open the event inspector");
    (dir, tty)
}

#[test]
fn eof_at_inspector_prompt_finishes_the_preview() {
    let (dir, mut tty) = preview();
    // Rust's ReadConsoleW wrapper treats Ctrl-Z as EOF on Windows.
    tty.send(if cfg!(windows) { "\x1a" } else { "\x04" });
    assert!(tty.exit(0).contains("manifest-15128.json"));
    assert!(dir.path().join("preview/manifest-15128.json").exists());
}

#[test]
fn resizing_and_interrupting_inspector_restores_the_terminal() {
    let (_dir, mut tty) = preview();
    tty.send(ENTER);
    tty.expect_row(30, "Enter select");
    tty.send(DOWN);
    tty.expect("▸ Relay List (kind 10002)");
    tty.resize(18, 88);
    tty.expect_row(16, "Enter select");
    tty.send(CTRL_C);
    tty.exit(0);
}

#[test]
fn inspect_unsigned_deployment_and_return_to_original_screen() {
    let (dir, mut tty) = preview();
    tty.send(ENTER);
    tty.expect_frame(include_str!("frames/inspector.txt"));
    assert!(tty.screen().alternate_screen());
    assert!(tty.screen().hide_cursor());
    let banner = tty.screen().cell(0, 0).unwrap();
    assert!(banner.bold());
    assert_eq!(banner.fgcolor(), Color::Idx(3));
    tty.send(DOWN);
    tty.expect("▸ Relay List (kind 10002)");
    tty.send("x");
    tty.send("j");
    tty.expect("▸ Server List (kind 10063)");
    tty.send(ENTER);
    tty.expect("Kind: 10063");
    tty.send(BACKSPACE);
    tty.expect("Event Inspector");
    tty.send("k");
    tty.expect("▸ Relay List");
    tty.send(UP);
    tty.expect("▸ Site Manifest");
    tty.send(ENTER);
    tty.expect("▸ ▸ path (2 file hashes)");
    tty.send(ENTER);
    tty.expect_frame(include_str!("frames/manifest.txt"));
    tty.send("e");
    tty.expect("Trail reports");
    tty.send("c");
    tty.expect("▸ ▸ path");
    assert!(!tty.screen().contents().contains("Trail reports"));
    tty.send(ESC);
    tty.expect("Event Inspector");
    tty.send("q");
    let summary = tty.exit(0);
    assert!(summary.contains("Total local files: 2"));
    assert!(summary.contains("manifest-15128.json"));
    let preview = read_json(&dir.path().join("preview/manifest-15128.json"));
    assert_eq!(preview["kind"], 15128);
    assert!(preview.get("sig").is_none());
}
