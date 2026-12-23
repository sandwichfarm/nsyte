use super::{Logger, cyan, green, logger, red};
use crate::Args;
use std::{
    env,
    io::{self, Write},
    sync::{LazyLock, Mutex, RwLock},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Interactive,
    NonInteractive,
    Debug,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Display {
    mode: Mode,
    verbose: bool,
}

impl Display {
    fn from_env() -> Self {
        Self::new(
            &env::var("NSITE_DISPLAY_MODE").unwrap_or_default(),
            &env::var("LOG_LEVEL").unwrap_or_default(),
        )
    }

    fn new(mode: &str, level: &str) -> Self {
        let verbose = mode.eq_ignore_ascii_case("debug");
        let mode = if verbose || level.eq_ignore_ascii_case("debug") {
            Mode::Debug
        } else if mode.eq_ignore_ascii_case("non-interactive") {
            Mode::NonInteractive
        } else {
            Mode::Interactive
        };
        Self { mode, verbose }
    }

    fn apply(&mut self, verbose: bool, non_interactive: bool) {
        self.verbose |= verbose;
        if non_interactive {
            self.mode = Mode::NonInteractive;
        } else if verbose && self.mode == Mode::Interactive {
            self.mode = Mode::Debug;
        }
    }
}

static DISPLAY: LazyLock<RwLock<Display>> = LazyLock::new(|| RwLock::new(Display::from_env()));

/// Apply command-specific preferences before constructing any status displays.
/// The CLI's interactive display mode is independent of whether stdin is a TTY.
pub fn configure(args: &Args) {
    let mut display = Display::from_env();
    let log = Logger::new("display");
    logger::initialize(args.command == "get" && args.get("output").is_none_or(str::is_empty));
    let name = match display.mode {
        Mode::Interactive => "interactive",
        Mode::NonInteractive => "non-interactive",
        Mode::Debug => "debug",
    };
    log.debug(format!("Display mode initialized to {name}"));
    if matches!(args.command.as_str(), "deploy" | "download") {
        let verbose = args.flag("verbose");
        let non_interactive = args.flag("non-interactive");
        display.apply(verbose, non_interactive);
        if non_interactive {
            log.debug("Display mode set to non-interactive");
        }
        if verbose {
            log.debug("Verbose mode set to true");
        }
    }
    *DISPLAY.write().unwrap() = display;
}

pub(super) fn mode() -> Mode {
    DISPLAY.read().unwrap().mode
}

pub fn interactive() -> bool {
    mode() == Mode::Interactive
}

pub fn non_interactive() -> bool {
    mode() == Mode::NonInteractive
}

pub fn debug() -> bool {
    mode() == Mode::Debug
}

pub fn verbose() -> bool {
    DISPLAY.read().unwrap().verbose
}

const CLEAR: &str = "\r\x1b[K";

/// Ephemeral status line. An additional message preserves the currently active status.
#[derive(Debug)]
pub struct StatusDisplay {
    interactive: bool,
    current: Mutex<String>,
}

impl Default for StatusDisplay {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusDisplay {
    pub fn new() -> Self {
        Self {
            interactive: interactive(),
            current: Mutex::new(String::new()),
        }
    }

    pub fn update(&self, message: impl AsRef<str>) {
        if self.interactive {
            let mut current = self.current.lock().unwrap();
            message.as_ref().clone_into(&mut current);
            print!("{CLEAR}{current}");
            let _ = io::stdout().flush();
        } else {
            println!("{}", cyan(message));
        }
    }

    pub fn success(&self, message: impl AsRef<str>) {
        self.complete(true, message);
    }

    pub fn error(&self, message: impl AsRef<str>) {
        self.complete(false, message);
    }

    pub fn complete(&self, success: bool, message: impl AsRef<str>) {
        self.clear();
        let message = message.as_ref();
        if success {
            println!("{}", green(format!("✓ {message}")));
        } else if !message.is_empty() {
            println!("{}", red(format!("✗ {message}")));
        }
    }

    pub fn clear(&self) {
        if self.interactive {
            self.current.lock().unwrap().clear();
            print!("{CLEAR}");
            let _ = io::stdout().flush();
        }
    }

    pub fn add_message(&self, message: impl AsRef<str>) {
        let message = message.as_ref();
        if self.interactive {
            let current = self.current.lock().unwrap();
            print!("{CLEAR}{message}\n{current}");
            let _ = io::stdout().flush();
        } else {
            println!("{message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_mode_precedence() {
        for (env, level, mode, verbose) in [
            ("", "", "interactive", false),
            ("other", "info", "interactive", false),
            ("INTERACTIVE", "debug", "debug", false),
            ("Non-Interactive", "INFO", "non-interactive", false),
            ("non-interactive", "DEBUG", "debug", false),
            ("DEBUG", "warn", "debug", true),
        ] {
            let d = Display::new(env, level);
            let mode = match mode {
                "debug" => Mode::Debug,
                "non-interactive" => Mode::NonInteractive,
                _ => Mode::Interactive,
            };
            assert_eq!(d, Display { mode, verbose });
            let mut options = d;
            options.apply(false, false);
            assert_eq!(options, d);
            options.apply(true, false);
            assert!(options.verbose);
            assert_eq!(
                options.mode,
                if mode == Mode::NonInteractive {
                    mode
                } else {
                    Mode::Debug
                }
            );
            options.apply(true, true);
            assert_eq!(options.mode, Mode::NonInteractive);
        }
        assert_eq!(
            [interactive(), non_interactive(), debug()]
                .into_iter()
                .filter(|v| *v)
                .count(),
            1
        );
        assert_eq!(verbose(), DISPLAY.read().unwrap().verbose);
    }

    #[test]
    fn ephemeral_and_logged_status_lifecycle() {
        let default = StatusDisplay::default();
        assert_eq!(default.interactive, interactive());
        for interactive in [true, false] {
            let status = StatusDisplay {
                interactive,
                ..StatusDisplay::new()
            };
            status.add_message("starting");
            status.update("one");
            status.update("two");
            status.add_message("independent line");
            assert_eq!(
                *status.current.lock().unwrap(),
                if interactive { "two" } else { "" }
            );
            status.success("sent");
            assert!(status.current.lock().unwrap().is_empty());
            status.update("Ω🌸".repeat(1024));
            status.error("failed");
            assert!(status.current.lock().unwrap().is_empty());
            status.update("cleared");
            status.complete(false, "");
            assert!(status.current.lock().unwrap().is_empty());
        }
    }
}
