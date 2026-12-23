use super::{
    RawMode, cyan, dim, gray, green, logger, red, server_color, server_symbol, width, yellow,
};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use std::{
    collections::HashMap,
    io::{self, IsTerminal, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAIN_WIDTH: usize = 30;
const SERVER_WIDTH: usize = 20;
const ERASE: &str = "\x1b[2K";

#[derive(Clone, Debug, Default)]
pub struct ServerProgress {
    pub total: usize,
    pub completed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub retrying: usize,
    pub finished_at: Option<Instant>,
}

#[derive(Clone, Debug, Default)]
pub struct ProgressData {
    pub total: usize,
    pub completed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub retrying: usize,
    pub in_progress: usize,
    pub server_progress: HashMap<String, ServerProgress>,
}

fn fraction(current: usize, total: usize, units: usize) -> usize {
    if total == 0 {
        0
    } else {
        (current.min(total) as f64 / total as f64 * units as f64) as usize
    }
}

/// File-count progress bar, including the empty (zero files) state.
pub fn progress_bar(current: usize, total: usize, width: usize) -> String {
    if total == 0 {
        return format!("[{}] 0%", "░".repeat(width));
    }
    let percent = fraction(current, total, 100);
    let filled = fraction(percent, 100, width);
    format!(
        "[{}{}] {percent}%",
        green("█".repeat(filled)),
        gray("░".repeat(width - filled))
    )
}

/// Standalone upload summary. For a live transfer use ProgressRenderer.
pub fn upload_progress(data: &ProgressData) -> String {
    let ProgressData {
        total,
        completed,
        failed,
        in_progress,
        ..
    } = *data;
    let percent = if total == 0 {
        100
    } else {
        fraction(completed, total, 100)
    };
    let filled = fraction(percent, 100, MAIN_WIDTH);
    let blocks = "█".repeat(filled);
    let bar = match percent {
        0..30 => red(blocks),
        30..70 => yellow(blocks),
        _ => green(blocks),
    };
    let remaining = "░".repeat(MAIN_WIDTH - filled);
    let done = green(format!("{completed} completed"));
    let failed = if failed == 0 {
        "0 failed".into()
    } else {
        red(format!("{failed} failed"))
    };
    let active = if in_progress == 0 {
        "0 in progress".into()
    } else {
        cyan(format!("{in_progress} in progress"))
    };
    format!("[{bar}{remaining}] {percent}% {done}, {failed}, {active} ({total} total)")
}

impl ServerProgress {
    fn done(&self) -> usize {
        self.completed.saturating_add(self.failed)
    }
    fn uploaded(&self) -> usize {
        self.completed.saturating_sub(self.skipped)
    }
    fn skipped(&self) -> usize {
        self.skipped.min(self.completed)
    }
    fn percent(&self) -> usize {
        fraction(self.done(), self.total, 100)
    }

    /// Retrying requests can still be counted after completion. Reserve blocks for unfinished work only.
    fn bar(&self, width: usize) -> String {
        let retries = self.retrying.min(self.total.saturating_sub(self.done()));
        let mut left = width;
        let mut segment = |n| {
            let count = fraction(n, self.total, width).min(left);
            left -= count;
            "█".repeat(count)
        };
        let success = green(segment(self.uploaded()));
        let skipped = dim(segment(self.skipped()));
        let retry = yellow(segment(retries));
        let failed = red(segment(self.failed));
        format!("{success}{skipped}{retry}{failed}{}", "░".repeat(left))
    }

    fn stats(&self) -> String {
        let mut stats = vec![format!("{} ok", self.uploaded())];
        if self.failed > 0 {
            stats.push(red(format!("{} fail", self.failed)))
        }
        if self.retrying > 0 {
            stats.push(yellow(format!("{} retry", self.retrying)))
        }
        if self.skipped() > 0 {
            stats.push(dim(format!("{} skip", self.skipped())))
        }
        stats.join(", ")
    }
}

fn short_name(server: &str) -> &str {
    let host = server
        .strip_prefix("https://")
        .or_else(|| server.strip_prefix("http://"))
        .unwrap_or(server);
    host.strip_suffix('/').unwrap_or(host)
}

/// Per-server bars use the same order, symbols and colors as the upload legend.
pub fn server_progress_bars(
    servers: &[String],
    data: &HashMap<String, ServerProgress>,
    start_time: Option<Instant>,
) -> String {
    // The display labels may coincide after removing credentials. Preserve each
    // original URL as the key for its independent transfer counters.
    let labels: Vec<_> = servers.iter().map(|url| super::display_url(url)).collect();
    let longest = labels
        .iter()
        .map(|s| width(short_name(s)))
        .max()
        .unwrap_or(0);
    servers
        .iter()
        .enumerate()
        .filter_map(|(index, server)| {
            let stats = data.get(server)?;
            let name = short_name(&labels[index]);
            let padded = format!("{name}{}", " ".repeat(longest - width(name)));
            let elapsed = stats
                .finished_at
                .zip(start_time)
                .map(|(end, start)| {
                    dim(format!(
                        " ({}s)",
                        end.saturating_duration_since(start).as_secs()
                    ))
                })
                .unwrap_or_default();
            Some(format!(
                "  {} {} [{}] {:>3}% | {}{elapsed}",
                server_color(index, server_symbol(index)),
                server_color(index, padded),
                stats.bar(SERVER_WIDTH),
                stats.percent(),
                stats.stats()
            ))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct View {
    servers: Vec<String>,
    start: Instant,
    expanded: bool,
    last_lines: usize,
    data: Option<ProgressData>,
}

impl View {
    fn new(servers: &[String]) -> Self {
        Self {
            servers: servers.to_vec(),
            start: Instant::now(),
            expanded: false,
            last_lines: 0,
            data: None,
        }
    }

    fn lines(&self, data: &ProgressData, columns: usize, elapsed: u64) -> Vec<String> {
        let stats = ServerProgress {
            total: data.total,
            completed: data.completed,
            failed: data.failed,
            skipped: data.skipped,
            retrying: data.retrying,
            finished_at: None,
        };
        let eta = if data.completed == 0 {
            "calculating...".to_owned()
        } else {
            let remaining = data.total.saturating_sub(data.completed);
            let seconds = (elapsed as f64 / data.completed as f64 * remaining as f64) as u64;
            format!("{seconds}s")
        };
        let mut segments = vec![
            format!("[{}] {}%", stats.bar(MAIN_WIDTH), stats.percent()),
            format!("{}/{}", stats.done(), data.total),
            format!(
                "{} ok, {} skip, {} retry, {} fail",
                stats.uploaded(),
                stats.skipped(),
                data.retrying,
                data.failed
            ),
            format!("{elapsed}s"),
            format!("ETA: {eta}"),
        ];
        if !self.servers.is_empty() {
            segments.push(dim(if self.expanded {
                "[s] hide servers"
            } else {
                "[s] servers"
            }));
        }
        let mut line = segments.remove(0);
        for segment in segments {
            if columns != 0 && width(&line) + 3 + width(&segment) > columns {
                break;
            }
            line.push_str(" | ");
            line.push_str(&segment);
        }
        let mut lines = vec![line];
        if self.expanded {
            let count = if columns == 0 { 60 } else { columns.min(60) };
            lines.push(dim("─".repeat(count)));
            let bars = server_progress_bars(&self.servers, &data.server_progress, Some(self.start));
            lines.extend(bars.lines().map(str::to_owned));
        }
        lines
    }

    fn frame(&mut self, lines: &[String]) -> String {
        let old = self.last_lines;
        self.last_lines = lines.len();
        let mut output = if old == 0 {
            "\n".to_owned()
        } else {
            format!("{}\r", up(old - 1))
        };
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                output.push('\n');
            }
            output.push_str(ERASE);
            output.push_str(line);
        }
        for _ in lines.len()..old {
            output.push_str("\n\x1b[2K");
        }
        output.push_str(&up(old.saturating_sub(lines.len())));
        output
    }

    fn clear(&mut self) -> String {
        let count = std::mem::take(&mut self.last_lines);
        if count == 0 {
            return format!("\r{ERASE}");
        }
        let up = up(count - 1);
        let lines = vec![ERASE; count].join("\n");
        format!("{up}\r{lines}{up}\r")
    }

    fn draw(&mut self) {
        if let Some(data) = &self.data {
            // crossterm may report the controlling terminal's size even when stdout
            // is redirected. A pipe has no width limit and keeps all summary fields.
            let columns = if io::stdout().is_terminal() {
                terminal::size()
                    .map(|(c, _)| usize::from(c))
                    .unwrap_or_default()
            } else {
                0
            };
            let lines = self.lines(data, columns, self.start.elapsed().as_secs());
            render(&self.frame(&lines));
        }
    }
}

fn up(rows: usize) -> String {
    if rows == 0 {
        String::new()
    } else {
        format!("\x1b[{rows}A")
    }
}

fn render(output: &str) {
    // Raw terminals do not translate newlines to carriage return + line feed.
    if terminal::is_raw_mode_enabled().unwrap_or(false) {
        print!("{}", output.replace('\n', "\r\n"));
    } else {
        print!("{output}");
    }
    let _ = io::stdout().flush();
}

struct Listener {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Listener {
    fn start(view: Arc<Mutex<View>>) -> Option<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return None;
        }
        Self::spawn(view, RawMode::enter())
    }

    fn spawn(view: Arc<Mutex<View>>, raw: io::Result<RawMode>) -> Option<Self> {
        let raw = raw.ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            // An input failure only disables the key listener. Never abort a transfer for it.
            let interrupted = Self::listen(&view, &signal, event::poll, event::read);
            drop(raw);
            if matches!(interrupted, Ok(true)) {
                std::process::exit(130);
            }
        });
        Some(Self { stop, thread })
    }

    fn listen(
        view: &Mutex<View>,
        stop: &AtomicBool,
        poll: fn(Duration) -> io::Result<bool>,
        read: fn() -> io::Result<Event>,
    ) -> io::Result<bool> {
        while !stop.load(Ordering::Acquire) {
            if !poll(Duration::from_millis(40))? {
                continue;
            }
            if Self::handle(view, read()?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Return true only for the interrupt chord. Ignore key releases and unrelated input.
    fn handle(view: &Mutex<View>, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('s') => {
                    let mut view = view.lock().unwrap();
                    view.expanded = !view.expanded;
                    view.draw();
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
                _ => {}
            },
            Event::Resize(..) => view.lock().unwrap().draw(),
            _ => {}
        }
        false
    }

    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

/// The listener owns raw input only while there are active server uploads.
pub struct ProgressRenderer {
    total: usize,
    view: Arc<Mutex<View>>,
    listener: Mutex<Option<Listener>>,
    logging: AtomicBool,
}

impl ProgressRenderer {
    pub fn new(total: usize, servers: &[String]) -> Self {
        Self {
            total,
            view: Arc::new(Mutex::new(View::new(servers))),
            listener: Mutex::default(),
            logging: AtomicBool::new(false),
        }
    }

    pub fn start(&self) {
        let mut view = self.view.lock().unwrap();
        view.start = Instant::now();
        view.last_lines = 0;
        view.data = None;
        if !view.servers.is_empty() && !self.logging.swap(true, Ordering::AcqRel) {
            logger::begin_progress();
            *self.listener.lock().unwrap() = Listener::start(Arc::clone(&self.view));
        }
    }

    pub fn update_count(&self, completed: usize) {
        self.update(&ProgressData {
            total: self.total,
            completed,
            in_progress: self.total.saturating_sub(completed),
            ..Default::default()
        });
    }

    pub fn update(&self, data: &ProgressData) {
        let mut view = self.view.lock().unwrap();
        view.data = Some(data.clone());
        view.draw();
    }

    fn finish(&self, clear: bool) {
        let listener = self.listener.lock().unwrap().take();
        if let Some(listener) = listener {
            listener.stop();
        }
        if clear {
            render(&self.view.lock().unwrap().clear());
        }
        if self.logging.swap(false, Ordering::AcqRel) {
            logger::end_progress();
        }
    }

    pub fn stop(&self) {
        self.finish(true);
    }

    pub fn complete(&self, success: bool, message: impl AsRef<str>) {
        self.finish(false);
        let elapsed = self.view.lock().unwrap().start.elapsed().as_secs();
        let status = if success {
            green("✓ SUCCESS")
        } else {
            red("✗ ERROR")
        };
        println!("\r\x1b[K{status}: {} (took {elapsed}s)", message.as_ref());
    }
}

impl Drop for ProgressRenderer {
    fn drop(&mut self) {
        if *self.logging.get_mut() {
            self.finish(true);
        }
    }
}

#[cfg(test)]
mod tests;
