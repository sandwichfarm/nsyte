//! Shared terminal formatting, display preferences and live progress.

mod display;
mod formatters;
mod logger;
mod progress;
mod style;
mod terminal;

pub use crate::listing::{ListTreeItem, list_tree};
pub use display::*;
pub use formatters::*;
pub use logger::{Logger, redact};
pub use progress::*;
pub use style::*;
pub(crate) use terminal::RawMode;
pub use terminal::TerminalGuard;

/// Enable Windows virtual terminal processing before direct ANSI output,
/// including parser diagnostics rendered before command configuration.
#[cfg(windows)]
pub(crate) fn init_ansi() {
    let _ = crossterm::ansi_support::supports_ansi();
}
