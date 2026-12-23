use super::*;
use crate::test_pty::Pty;
use crate::ui::{TerminalGuard, strip_ansi};
use portable_pty::{CommandBuilder, PtySize};
use std::env;

fn sample() -> ProgressData {
    ProgressData {
        total: 10,
        completed: 5,
        skipped: 2,
        failed: 1,
        retrying: 2,
        in_progress: 4,
        server_progress: HashMap::from([(
            "https://probe.invalid/".to_owned(),
            ServerProgress {
                total: 10,
                completed: 5,
                skipped: 2,
                failed: 1,
                retrying: 2,
                finished_at: None,
            },
        )]),
    }
}

#[test]
fn upload_and_file_bars_distinguish_zero_totals() {
    assert_eq!(progress_bar(0, 0, 4), "[░░░░] 0%");
    assert_eq!(strip_ansi(&progress_bar(1, 3, 8)), "[██░░░░░░] 33%");
    assert_eq!(strip_ansi(&progress_bar(3, 2, 4)), "[████] 100%");
    let empty = strip_ansi(&upload_progress(&ProgressData::default()));
    assert_eq!(
        empty,
        format!(
            "[{}] 100% 0 completed, 0 failed, 0 in progress (0 total)",
            "█".repeat(30)
        )
    );
    for (count, percent, blocks) in [
        (1, 10, 3),
        (3, 30, 9),
        (5, 50, 15),
        (7, 70, 21),
        (10, 100, 30),
    ] {
        let data = ProgressData {
            completed: count,
            ..sample()
        };
        let result = upload_progress(&data);
        let filled = "█".repeat(blocks);
        assert!(result.contains(&match percent {
            0..30 => red(&filled),
            30..70 => yellow(&filled),
            _ => green(&filled),
        }));
        assert!(strip_ansi(&result).ends_with(&format!(
            "{percent}% {count} completed, 1 failed, 4 in progress (10 total)"
        )));
    }
}

#[test]
fn retry_and_skip_overlap_never_expand_bars() {
    let stats = ServerProgress {
        total: 10,
        completed: 5,
        skipped: 2,
        failed: 1,
        retrying: 2,
        finished_at: None,
    };
    let expected = [
        green("███"),
        dim("██"),
        yellow("██"),
        red("█"),
        "░░".to_owned(),
    ]
    .concat();
    assert_eq!(stats.bar(10), expected);
    assert_eq!(strip_ansi(&stats.stats()), "3 ok, 1 fail, 2 retry, 2 skip");
    let overlap = ServerProgress {
        total: 4,
        completed: 4,
        retrying: 3,
        skipped: 5,
        ..Default::default()
    };
    assert_eq!(strip_ansi(&overlap.bar(20)), "█".repeat(20));
    assert_eq!(strip_ansi(&overlap.stats()), "0 ok, 3 retry, 4 skip");
    assert_eq!(overlap.percent(), 100);
    let overshoot = ServerProgress {
        total: 1,
        completed: usize::MAX,
        failed: 1,
        ..Default::default()
    };
    assert_eq!(width(&overshoot.bar(30)), 30);
    assert_eq!(overshoot.percent(), 100);
    assert_eq!(ServerProgress::default().percent(), 0);
}

#[test]
fn server_data_respects_order_missing_rows_padding_and_elapsed_time() {
    let now = Instant::now();
    let servers = [
        "http://a/",
        "https://missing",
        "https://probe.invalid/",
        "plain",
    ]
    .map(str::to_owned);
    let mut data = sample().server_progress;
    data.insert(
        servers[0].clone(),
        ServerProgress {
            total: 1,
            completed: 1,
            finished_at: Some(now + Duration::from_secs(8)),
            ..Default::default()
        },
    );
    data.insert(servers[3].clone(), ServerProgress::default());
    assert_eq!(server_progress_bars(&[], &data, None), "");
    let text = strip_ansi(&server_progress_bars(&servers, &data, Some(now)));
    let lines = text.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0],
        format!("  ■ a             [{}] 100% | 1 ok (8s)", "█".repeat(20))
    );
    assert_eq!(
        lines[1],
        format!(
            "  ◆ probe.invalid [{}░░░░]  60% | 3 ok, 1 fail, 2 retry, 2 skip",
            "█".repeat(16)
        )
    );
    assert_eq!(
        lines[2],
        format!("  ★ plain         [{}]   0% | 0 ok", "░".repeat(20))
    );
    assert!(!server_progress_bars(&servers, &data, None).contains("(8s)"));
}

#[test]
fn segments_eta_and_server_toggle_adjust_to_terminal_width() {
    let mut view = View::new(&["https://probe.invalid/".into()]);
    let data = sample();
    let full = strip_ansi(&view.lines(&data, 250, 10)[0]);
    assert!(
        full.ends_with("60% | 6/10 | 3 ok, 2 skip, 2 retry, 1 fail | 10s | ETA: 10s | [s] servers")
    );
    assert_eq!(full, strip_ansi(&view.lines(&data, 0, 10)[0]));
    let narrow = strip_ansi(&view.lines(&data, 40, 10)[0]);
    assert!(narrow.ends_with("60%"));
    assert!(!narrow.contains(" | "));
    let starting = view.lines(&ProgressData::default(), 0, 1);
    assert!(starting[0].contains("ETA: calculating..."));
    view.expanded = true;
    let expanded = view.lines(&data, 0, 4);
    assert_eq!(expanded.len(), 3);
    assert!(expanded[0].contains("[s] hide servers"));
    assert_eq!(width(&expanded[1]), 60);
    assert!(expanded[2].contains("probe.invalid"));
    assert_eq!(width(&view.lines(&data, 38, 4)[1]), 38);
    assert_eq!(view.lines(&data, 200, 4).len(), 3);
    let download = View::new(&[]);
    let normal = download.lines(&data, 200, 0);
    assert_eq!(normal.len(), 1);
    assert!(normal[0].ends_with("ETA: 0s"));
}

#[test]
fn redraw_and_clear_move_cursor_back_after_shrinking() {
    let mut view = View::new(&[]);
    view.draw();
    assert_eq!(view.clear(), "\r\x1b[2K");
    let lines = ["A", "B", "C"].map(str::to_owned);
    assert_eq!(view.frame(&lines), "\n\x1b[2KA\n\x1b[2KB\n\x1b[2KC");
    assert_eq!(
        view.frame(&lines[..1]),
        "\x1b[2A\r\x1b[2KA\n\x1b[2K\n\x1b[2K\x1b[2A"
    );
    assert_eq!(view.frame(&lines), "\r\x1b[2KA\n\x1b[2KB\n\x1b[2KC");
    assert_eq!(view.clear(), "\x1b[2A\r\x1b[2K\n\x1b[2K\n\x1b[2K\x1b[2A\r");
    assert_eq!(view.last_lines, 0);
}

#[test]
fn download_and_progress_lifecycle() {
    let progress = ProgressRenderer::new(4, &[]);
    progress.start();
    progress.update_count(1);
    {
        let view = progress.view.lock().unwrap();
        let data = view.data.as_ref().unwrap();
        assert_eq!((data.completed, data.in_progress), (1, 3));
    }
    progress.update_count(4);
    progress.complete(true, "downloaded");
    progress.stop();
    progress.complete(false, "error");
}

const CHILD_MODE: &str = "NSYTE_PROGRESS_TEST_MODE";
const KEYBOARD_TEST: [&str; 3] = [
    "--exact",
    "ui::progress::tests::keyboard_session",
    "--nocapture",
];

fn redirected_progress() {
    assert!(io::stdin().is_terminal());
    assert!(!io::stdout().is_terminal());
    let was_raw = terminal::is_raw_mode_enabled().unwrap();
    let progress = ProgressRenderer::new(10, &["https://probe.invalid/".into()]);
    progress.start();
    assert!(progress.listener.lock().unwrap().is_none());
    assert_eq!(terminal::is_raw_mode_enabled().unwrap(), was_raw);
    progress.update(&sample());
    progress.complete(true, "redirected");
}

fn child_progress(interrupt: bool) {
    #[cfg(windows)]
    crate::ui::init_ansi();
    assert!(io::stdin().is_terminal() && io::stdout().is_terminal());
    let was_raw = terminal::is_raw_mode_enabled().unwrap();
    {
        let _screen = TerminalGuard::enter().unwrap();
        assert!(terminal::is_raw_mode_enabled().unwrap());
        drop(RawMode::enter().unwrap());
        assert!(terminal::is_raw_mode_enabled().unwrap());
    }
    assert_eq!(terminal::is_raw_mode_enabled().unwrap(), was_raw);
    let progress = ProgressRenderer::new(10, &["https://probe.invalid/".into()]);
    progress.start();
    progress.start();
    progress.update(&sample());
    assert!(terminal::is_raw_mode_enabled().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut expanded = false;
    loop {
        let active = progress.view.lock().unwrap().expanded;
        if expanded && !active && !interrupt {
            break;
        }
        if active && !expanded {
            expanded = true;
            println!("\r\nexpanded-ready");
        }
        assert!(Instant::now() < deadline, "no input from parent");
        thread::sleep(Duration::from_millis(10));
    }
    // Keep the collapsed frame on screen until the parent has seen it.
    // ConPTY coalesces rapid redraws, including the final clear on stop.
    progress.finish(false);
    assert_eq!(terminal::is_raw_mode_enabled().unwrap(), was_raw);
    {
        let _raw = RawMode::enter().unwrap();
        println!("\r\ncollapsed-ready");
        while !matches!(event::read().unwrap(), Event::Key(key) if key.code == KeyCode::Enter) {}
    }
    progress.stop();
    progress.complete(true, "finished");
}

#[test]
fn keyboard_session() {
    if let Ok(mode) = env::var(CHILD_MODE) {
        if mode == "redirected" {
            redirected_progress();
            return;
        }
        if mode == "finish" {
            // Inherit only the terminal input, as in `nsyte deploy > log`.
            // The progress listener must leave the user's keyboard alone.
            let result = std::process::Command::new(env::current_exe().unwrap())
                .args(KEYBOARD_TEST)
                .env(CHILD_MODE, "redirected")
                .stdin(std::process::Stdio::inherit())
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let output = strip_ansi(&String::from_utf8(result.stdout).unwrap());
            assert!(output.contains("SUCCESS: redirected"), "{output:?}");
        }
        child_progress(mode == "interrupt");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    for (mode, exit) in [("finish", 0), ("interrupt", 130)] {
        let size = PtySize {
            rows: 30,
            cols: 180,
            ..Default::default()
        };
        let mut command = CommandBuilder::new(env::current_exe().unwrap());
        command.args(KEYBOARD_TEST);
        command.cwd(home.path());
        command.env("HOME", home.path());
        command.env("USERPROFILE", home.path());
        command.env(CHILD_MODE, mode);
        command.env("NO_COLOR", "1");
        command.env_remove("FORCE_COLOR");
        command.env("TERM", "xterm-256color");
        let mut pty = Pty::spawn(command, size);
        let mut terminal = vt100::Parser::new(size.rows, size.cols, 0);
        let mut bytes = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut step = 0;
        let result = loop {
            if let Some(result) = pty.child.try_wait().unwrap() {
                break result;
            }
            assert!(
                Instant::now() < deadline,
                "keyboard session stalled at step {step}: {:?}",
                terminal.screen().contents()
            );
            let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(10)) else {
                thread::yield_now();
                continue;
            };
            bytes.extend_from_slice(&chunk);
            terminal.process(&chunk);
            let screen = terminal.screen().contents();
            match step {
                0 if screen.contains("[s] servers") => pty.send(b"zs"),
                1 if screen.contains("expanded-ready")
                    && screen.contains("probe.invalid")
                    && screen.contains("[s] hide servers") =>
                {
                    pty.send(if exit == 130 { b"\x03" } else { b"s" });
                }
                2 if screen.contains("collapsed-ready") && screen.contains("[s] servers") => {
                    pty.send(b"\r")
                }
                _ => continue,
            }
            step += 1;
        };
        // Closing the master is required to finish draining ConPTY on Windows.
        drop(pty.master.take());
        bytes.extend(pty.output.iter().flatten());
        let output = String::from_utf8_lossy(&bytes);
        assert_eq!(result.exit_code(), exit, "{output:?}");
        assert_eq!(step, if exit == 0 { 3 } else { 2 }, "{output:?}");
        if exit == 0 {
            assert!(output.contains("SUCCESS: finished"), "{output:?}");
        }
        #[cfg(unix)]
        for code in ["\x1b[?1049h", "\x1b[?25l", "\x1b[?25h", "\x1b[?1049l"] {
            assert!(output.contains(code), "{output:?}");
        }
    }
}

#[test]
fn keyboard_failures_do_not_abort_a_transfer() {
    let view = Arc::new(Mutex::new(View::new(&[])));
    let stop = AtomicBool::new(false);
    assert!(Listener::spawn(view.clone(), Err(io::Error::other("no terminal"))).is_none());
    let poll_error = Listener::listen(&view, &stop, |_| Err(io::Error::other("poll")), event::read);
    assert_eq!(poll_error.unwrap_err().to_string(), "poll");
    let read_error = Listener::listen(&view, &stop, |_| Ok(true), || Err(io::Error::other("read")));
    assert_eq!(read_error.unwrap_err().to_string(), "read");
}

#[test]
fn resize_and_non_press_input_do_not_toggle_servers() {
    use event::KeyEvent;
    let view = Mutex::new(View::new(&[]));
    assert!(!Listener::handle(&view, Event::Resize(120, 50)));
    assert!(!Listener::handle(&view, Event::FocusLost));
    let mut key = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE);
    key.kind = KeyEventKind::Release;
    assert!(!Listener::handle(&view, Event::Key(key)));
    assert!(!view.lock().unwrap().expanded);
    assert!(!Listener::handle(
        &view,
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE))
    ));
}
