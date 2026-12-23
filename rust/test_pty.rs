//! Unit-test drivers for commands that own stdin and stdout.
#[path = "../tests/terminal/pty.rs"]
mod terminal;
pub(crate) use terminal::Pty;

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, PtySize};
use std::{
    env,
    path::Path,
    time::{Duration, Instant},
};

const CHILD: &str = "NSYTE_PROMPT_UNIT_CHILD";

pub(crate) fn in_prompt_child() -> bool {
    let child = env::var_os(CHILD).is_some();
    #[cfg(windows)]
    if child {
        crate::ui::init_ansi();
    }
    child
}

/// Run one unit test on a fresh terminal. Wait for its prompt before sending
/// the response so an interrupt goes to the line editor, not the test runner.
pub(crate) fn answer_prompt(
    home: &Path,
    test: &str,
    prompt: &str,
    answer: &[u8],
) -> Result<String> {
    let mut command = CommandBuilder::new(env::current_exe()?);
    command.args(["--exact", test, "--nocapture"]);
    command.cwd(home);
    for name in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(name, home);
    }
    command.env(CHILD, "1");
    command.env("NO_COLOR", "1");
    command.env_remove("FORCE_COLOR");
    command.env("TERM", "xterm-256color");
    command.env("NSYTE_TEST_MODE", "true");
    command.env("NSYTE_DISCOVERY_RELAYS", "");
    command.env("NSYTE_BROADCAST_RELAYS", "");
    let size = PtySize {
        rows: 40,
        cols: 120,
        ..Default::default()
    };
    let mut pty = Pty::spawn(command, size);
    let mut terminal = vt100::Parser::new(size.rows, size.cols, 0);
    let deadline = Instant::now() + Duration::from_secs(12);
    while !terminal.screen().contents().contains(prompt) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let chunk = pty.output.recv_timeout(remaining).context(format!(
            "Waiting for {prompt:?} in {test}: {}",
            terminal.screen().contents()
        ))?;
        terminal.process(&chunk);
    }
    let mut status = pty.child.try_wait()?;
    assert!(status.is_none(), "{test} exited before accepting input");
    pty.send(answer);

    // The PTY's background reader keeps collecting output. Wait for the
    // command to finish before checking its final screen, including cleanup.
    while status.is_none() {
        assert!(Instant::now() < deadline, "{test} stalled after {prompt:?}");
        std::thread::sleep(Duration::from_millis(10));
        status = pty.child.try_wait()?;
    }
    // Close ConPTY before draining its remaining output on Windows.
    drop(pty.master.take());
    for chunk in pty.output.iter() {
        terminal.process(&chunk);
    }
    let output = terminal.screen().contents();
    assert_eq!(status.unwrap().exit_code(), 0, "{output}");
    Ok(output)
}
