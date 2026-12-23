//! Exercise the real executable with a controlling terminal. Wait for rendered
//! text, so a cursor move, a redraw or a split UTF-8 character is harmless.

use std::{
    env,
    path::Path,
    sync::mpsc::RecvTimeoutError,
    thread,
    time::{Duration, Instant},
};

use portable_pty::{CommandBuilder, PtySize};
use unicode_width::UnicodeWidthStr;
use vt100::{Color, Parser, Screen};

#[path = "pty.rs"]
mod pty;
use pty::Pty;

const TIMEOUT: Duration = Duration::from_secs(15);
pub const DOWN: &str = "\x1b[B";
pub const UP: &str = "\x1b[A";
pub const ESC: &str = "\x1b";
pub const ENTER: &str = "\r";
pub const BACKSPACE: &str = "\x7f";
pub const CTRL_C: &str = "\x03";

pub struct Terminal {
    pty: Pty,
    parser: Parser,
    private: bool,
}

impl Terminal {
    pub fn start(directory: &Path, args: &[&str]) -> Self {
        Self::with_relay(directory, args, "")
    }

    pub fn no_color(directory: &Path, args: &[&str]) -> Self {
        Self::spawn(directory, args, "", true)
    }

    pub fn with_relay(directory: &Path, args: &[&str], relay: &str) -> Self {
        Self::spawn(directory, args, relay, false)
    }

    fn spawn(directory: &Path, args: &[&str], relay: &str, no_color: bool) -> Self {
        let size = PtySize {
            rows: 32,
            cols: 132,
            ..Default::default()
        };
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_nsyte"));
        command.args(args);
        command.cwd(directory);
        // Keep CI, display settings and real credentials out of the child.
        // Preserve the compiler's profile destination for cargo llvm-cov.
        command.env_clear();
        for name in ["SystemRoot", "LLVM_PROFILE_FILE"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            command.env(name, directory);
        }
        if no_color {
            command.env("NO_COLOR", "1");
            command.env("FORCE_COLOR", "");
        }
        command.env("TERM", "xterm-256color");
        command.env("LANG", "en_US.UTF-8");
        command.env("NSYTE_TEST_MODE", "true");
        command.env("NSYTE_DISABLE_KEYCHAIN", "true");
        command.env("NSYTE_FORCE_ENCRYPTED_STORAGE", "true");
        command.env("NSYTE_DISCOVERY_RELAYS", relay);
        command.env("NSYTE_BROADCAST_RELAYS", relay);
        command.env("NSYTE_DEFAULT_SERVERS", "");

        Self {
            pty: Pty::spawn(command, size),
            parser: Parser::new(size.rows, size.cols, 0),
            private: false,
        }
    }

    /// Never include a generated or imported credential in diagnostics.
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(rows, cols);
        self.pty
            .master
            .as_ref()
            .unwrap()
            .resize(PtySize {
                rows,
                cols,
                ..Default::default()
            })
            .unwrap();
    }

    /// Reference frames were recorded from the Deno 0.29.2 CLI at 132×32.
    /// Keep terminal row numbers and left padding, ignoring only right padding
    /// and blank lines. The test runner only needs the native binary.
    #[track_caller]
    pub fn expect_frame(&mut self, reference: &str) {
        self.wait_for(reference, |screen| {
            let actual = screen
                .rows(0, screen.size().1)
                .enumerate()
                .filter(|(_, row)| !row.trim_end().is_empty())
                .map(|(row, text)| format!("{:02} |{}", row + 1, text.trim_end()));
            // str::lines accepts LF and Git's Windows CRLF checkouts alike.
            actual.eq(reference.lines())
        });
    }

    #[track_caller]
    pub fn expect_row(&mut self, row: u16, label: &str) {
        self.wait_for(label, |screen| {
            screen
                .rows(0, screen.size().1)
                .nth(usize::from(row))
                .is_some_and(|line| line.contains(label))
        });
    }

    pub fn screen(&self) -> &Screen {
        self.parser.screen()
    }

    pub fn send(&mut self, keys: &str) {
        self.pty.send(keys.as_bytes());
    }

    /// A password or raw-mode prompt can be flushed before the terminal mode
    /// actually changes. Wait for echo to be disabled before sending bytes.
    pub fn send_unbuffered(&mut self, keys: &str) {
        #[cfg(unix)]
        {
            let deadline = Instant::now() + TIMEOUT;
            let master = self.pty.master.as_ref().unwrap();
            while master.get_termios().is_some_and(|mode| {
                mode.local_flags
                    .iter_names()
                    .any(|(name, _)| name == "ECHO")
            }) {
                assert!(Instant::now() < deadline, "terminal echo remained on");
                thread::sleep(Duration::from_millis(1));
            }
        }
        self.send(keys);
    }

    #[track_caller]
    pub fn expect(&mut self, text: &str) {
        self.wait_for(text, |screen| screen.contents().contains(text));
    }

    #[track_caller]
    pub fn expect_line_ending(&mut self, label: &str) {
        self.wait_for(label, |screen| {
            screen
                .contents()
                .lines()
                .any(|line| line.trim_end().ends_with(label))
        });
    }

    #[track_caller]
    pub fn expect_selection(&mut self, label: &str) {
        self.wait_for(label, |screen| {
            screen.rows(0, screen.size().1).enumerate().any(|(y, row)| {
                let Some((before, _)) = row.split_once(label) else {
                    return false;
                };
                let x = before.width() as u16;
                screen
                    .cell(y as u16, x)
                    .is_some_and(|cell| cell.bgcolor() == Color::Idx(5))
            })
        });
    }

    #[track_caller]
    fn wait_for(&mut self, label: &str, ready: impl Fn(&Screen) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !ready(self.screen()) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "Waiting for {label:?}\n{}",
                self.diagnostic()
            );
            match self.pty.output.recv_timeout(remaining) {
                Ok(bytes) => self.parser.process(&bytes),
                Err(error) => panic!("Waiting for {label:?}: {error}\n{}", self.diagnostic()),
            }
        }
    }

    fn diagnostic(&self) -> String {
        if self.private {
            return "[private screen redacted]".to_owned();
        }
        self.screen()
            .contents()
            .replace(super::relay::SEC, "[redacted]")
    }

    /// Check the process status *and* the user's terminal after the final redraw.
    #[track_caller]
    pub fn exit(mut self, code: u32) -> String {
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            if let Some(status) = self.pty.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "CLI did not exit\n{}",
                self.diagnostic()
            );
            match self.pty.output.recv_timeout(Duration::from_millis(10)) {
                Ok(bytes) => self.parser.process(&bytes),
                Err(RecvTimeoutError::Disconnected) => thread::yield_now(),
                Err(RecvTimeoutError::Timeout) => (),
            }
        };
        // Close ConPTY on Windows before waiting for its output pipe to close.
        drop(self.pty.master.take());
        loop {
            match self
                .pty
                .output
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(bytes) => self.parser.process(&bytes),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => panic!("PTY output did not close"),
            }
        }
        assert_eq!(status.signal(), None, "{status}\n{}", self.diagnostic());
        assert_eq!(status.exit_code(), code, "{}", self.diagnostic());
        assert!(
            !self.screen().alternate_screen(),
            "left alternate screen active"
        );
        assert!(!self.screen().hide_cursor(), "left cursor hidden");
        let text = self.screen().contents();
        assert!(
            !text.contains(super::relay::SEC),
            "test key echoed to terminal"
        );
        text
    }
}

#[test]
fn conpty_startup_answers_fragmented_queries_before_the_application_screen() {
    let mut parser = Parser::new_with_callbacks(1, 1, 0, pty::Startup::default());
    for byte in b"\x1b[6n\x1b[c\x1b[?9001h\x1b[?1004h" {
        parser.process(&[*byte]);
    }
    assert!(parser.callbacks().complete);
    assert_eq!(parser.callbacks().replies, b"\x1b[1;1R\x1b[?1;2c");
    parser.process(b"\x1b[6n\x1b[0c");
    assert_eq!(parser.callbacks().replies, b"\x1b[1;1R\x1b[?1;2c");
}
