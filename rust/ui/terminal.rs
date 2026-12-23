#[cfg(not(windows))]
use crossterm::terminal;
use crossterm::{
    cursor::{Hide, Show},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen},
};
#[cfg(windows)]
use crossterm_winapi::{ConsoleMode, Handle};
use std::io::{self, Write};

/// Raw-mode lease. Preserve the previous mode if a screen is already using it.
#[derive(Default)]
pub(crate) struct RawMode {
    #[cfg(not(windows))]
    acquired: bool,
    #[cfg(windows)]
    original: Option<(ConsoleMode, u32)>,
}

// The Win32 input flags are independent of ENABLE_VIRTUAL_TERMINAL_PROCESSING,
// which is an output flag. crossterm 0.29's raw mode alone leaves resize events
// disabled when the console did not already have ENABLE_WINDOW_INPUT.
#[cfg(any(windows, test))]
fn windows_raw_input(flags: u32) -> u32 {
    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_WINDOW_INPUT: u32 = 0x0008;
    (flags & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
        | ENABLE_WINDOW_INPUT
}

#[cfg(windows)]
impl RawMode {
    pub(crate) fn enter() -> io::Result<Self> {
        let console = ConsoleMode::from(Handle::current_in_handle()?);
        let original = console.mode()?;
        let raw = windows_raw_input(original);
        if original == raw {
            return Ok(Self::default());
        }
        console.set_mode(raw)?;
        Ok(Self {
            original: Some((console, original)),
        })
    }
}

#[cfg(not(windows))]
impl RawMode {
    pub(crate) fn enter() -> io::Result<Self> {
        Self::acquire(terminal::is_raw_mode_enabled(), terminal::enable_raw_mode)
    }

    fn acquire(enabled: io::Result<bool>, enable: fn() -> io::Result<()>) -> io::Result<Self> {
        let acquire = !enabled?;
        if acquire {
            enable()?;
        }
        Ok(Self { acquired: acquire })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some((console, flags)) = &self.original {
            let _ = console.set_mode(*flags);
        }
        #[cfg(not(windows))]
        if self.acquired {
            let _ = terminal::disable_raw_mode();
        }
    }
}

/// Restores the cursor, primary screen and input mode on success, error or unwinding.
#[must_use]
pub struct TerminalGuard {
    output: Box<dyn Write + Send + Sync>,
    _raw: RawMode,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        Self::open(Box::new(io::stdout()), RawMode::enter())
    }

    fn open(output: Box<dyn Write + Send + Sync>, raw: io::Result<RawMode>) -> io::Result<Self> {
        // Construct the guard before writing anything, so even a partial write gets restored.
        let mut guard = Self { output, _raw: raw? };
        execute!(guard.output, EnterAlternateScreen, Hide)?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(self.output, Show, LeaveAlternateScreen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct BrokenScreen {
        pending: Arc<Mutex<Vec<u8>>>,
        flushes: Arc<Mutex<usize>>,
    }

    impl Write for BrokenScreen {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.pending.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut count = self.flushes.lock().unwrap();
            *count += 1;
            if *count == 1 {
                Err(io::Error::other("flush"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn windows_raw_input_preserves_unrelated_flags_and_requests_resize_events() {
        for original in 0..=0x3ff {
            let raw = windows_raw_input(original);
            assert_eq!(raw & 0x000f, 0x0008);
            assert_eq!(raw & !0x000f, original & !0x000f);
            assert_eq!(windows_raw_input(raw), raw);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn raw_mode_query_and_acquisition_errors_are_reported() {
        let query = RawMode::acquire(Err(io::Error::other("query")), terminal::enable_raw_mode);
        assert!(TerminalGuard::open(Box::new(io::sink()), query).is_err());
        let acquire = RawMode::acquire(Ok(false), || Err(io::Error::other("enter")));
        assert!(acquire.is_err());
    }

    #[test]
    fn partial_screen_writes_are_restored() {
        let writer = BrokenScreen::default();
        assert!(TerminalGuard::open(Box::new(writer.clone()), Ok(RawMode::default())).is_err());
        // Legacy Windows consoles flush before each direct WinAPI command.
        assert!(*writer.flushes.lock().unwrap() >= 2);
        #[cfg(unix)]
        assert!(
            writer
                .pending
                .lock()
                .unwrap()
                .ends_with(b"\x1b[?25h\x1b[?1049l")
        );
    }
}
