//! Shared structured command logging. Sanitize data before storing or formatting a line.

use super::{cyan, gray, green, interactive, red, yellow};
use chrono::{SecondsFormat, Utc};
use regex::Regex;
use std::{
    env,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const REDACTED: &str = "[redacted sensitive log message]";
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i)\b(?:nsec1[qpzry9x8gf2tvdw0s3jn54khce6mua7l]{20,}|nbunksec1[a-z0-9]{20,}|[0-9a-f]{64})\b",
    r"|\b(?:bunker|nostrconnect)://\S+"
)).unwrap()
});

/// Replace whole diagnostic lines that include key material or a private connection URI.
pub fn redact(value: &str) -> &str {
    if SENSITIVE.is_match(value) {
        REDACTED
    } else {
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Debug,
    Info,
    Warn,
    Error,
    Off,
    Success,
}

impl Level {
    fn parse(level: &str) -> Self {
        match level {
            "debug" => Self::Debug,
            "info" | "" => Self::Info,
            "warn" => Self::Warn,
            "error" => Self::Error,
            _ => Self::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Success => "SUCCESS",
            Self::Off => "NONE",
        }
    }

    fn format(self, namespace: &str, message: &str) -> String {
        let label = self.label();
        let (label, namespace) = match self {
            Self::Debug => (gray(label), gray(namespace)),
            Self::Info => (green(label), cyan(namespace)),
            Self::Warn => (yellow(label), yellow(namespace)),
            Self::Error => (red(label), red(namespace)),
            Self::Success => (green(label), green(namespace)),
            Self::Off => (label.into(), namespace.into()),
        };
        format!("[{label}] {namespace}: {message}")
    }
}

#[derive(Default)]
struct LogState {
    file: Option<File>,
    queue: Option<Vec<(Level, String)>>,
}

impl LogState {
    fn open(&mut self, directory: &Path) -> io::Result<PathBuf> {
        let path = directory.join("nsyte.log");
        // Publish a private file atomically, never following an existing link in a temp dir.
        let temp = tempfile::NamedTempFile::new_in(directory)?;
        self.file = Some(temp.persist(&path)?);
        self.write_file(
            Level::Info,
            "logger",
            &format!("Debug logging enabled - writing to {}", path.display()),
        );
        Ok(path)
    }

    fn write_file(&mut self, level: Level, namespace: &str, message: &str) {
        if let Some(file) = &mut self.file {
            let time = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            let _ = writeln!(file, "{time} [{}] {namespace}: {message}", level.label());
            let _ = file.sync_data();
        }
    }

    fn record(
        &mut self,
        level: Level,
        namespace: &str,
        message: &str,
        interactive: bool,
    ) -> Option<String> {
        let message = redact(message);
        self.write_file(level, namespace, message);
        if let Some(queue) = &mut self.queue
            && matches!(level, Level::Info | Level::Warn | Level::Error)
        {
            queue.push((level, level.format(namespace, message)));
            return None;
        }
        (!interactive || level == Level::Error).then(|| level.format(namespace, message))
    }

    fn take_queue(&mut self, interactive: bool) -> Vec<(Level, String)> {
        let queue = self.queue.take().unwrap_or_default();
        if interactive { Vec::new() } else { queue }
    }
}

static STATE: LazyLock<Mutex<LogState>> = LazyLock::new(Mutex::default);

// Raw downloads own stdout. Route every diagnostic to stderr, including setup.
static STDERR_ONLY: AtomicBool = AtomicBool::new(false);

pub(super) fn initialize(binary_output: bool) {
    STDERR_ONLY.store(binary_output, Ordering::Relaxed);
    if env::var("LOG_LEVEL").as_deref() == Ok("debug") {
        let dir = ["TMPDIR", "TMP", "TEMP"]
            .into_iter()
            .filter_map(env::var_os)
            .find(|s| !s.is_empty())
            .map_or_else(env::temp_dir, PathBuf::from);
        match STATE.lock().unwrap().open(&dir) {
            Ok(path) => print_log(
                Level::Info,
                &gray(format!(
                    "Debug logging enabled - writing to {}",
                    path.display()
                )),
            ),
            Err(error) => eprintln!("{}", red(format!("Failed to initialize log file: {error}"))),
        }
    }
}

pub(super) fn begin_progress() {
    STATE.lock().unwrap().queue.get_or_insert_default();
}

pub(super) fn end_progress() {
    let queue = STATE.lock().unwrap().take_queue(interactive());
    for (level, line) in queue {
        print_log(level, &line);
    }
}

fn print_log(level: Level, line: &str) {
    if level == Level::Error || STDERR_ONLY.load(Ordering::Relaxed) {
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
}

/// A namespaced logger with the CLI's LOG_LEVEL threshold and display preferences.
#[derive(Clone, Debug)]
pub struct Logger {
    namespace: String,
    minimum: Level,
}

impl Logger {
    pub fn new(namespace: &str) -> Self {
        Self {
            namespace: redact(namespace).to_owned(),
            minimum: Level::parse(&env::var("LOG_LEVEL").unwrap_or_default()),
        }
    }

    fn log(&self, level: Level, message: &str) {
        if level < self.minimum {
            return;
        }
        let line = STATE
            .lock()
            .unwrap()
            .record(level, &self.namespace, message, interactive());
        if let Some(line) = line {
            print_log(level, &line);
        }
    }

    pub fn debug(&self, message: impl AsRef<str>) {
        self.log(Level::Debug, message.as_ref())
    }
    pub fn info(&self, message: impl AsRef<str>) {
        self.log(Level::Info, message.as_ref())
    }
    pub fn warn(&self, message: impl AsRef<str>) {
        self.log(Level::Warn, message.as_ref())
    }
    pub fn error(&self, message: impl AsRef<str>) {
        self.log(Level::Error, message.as_ref())
    }
    pub fn success(&self, message: impl AsRef<str>) {
        self.log(Level::Success, message.as_ref())
    }
}

#[cfg(test)]
mod tests;
