//! Render a viewport in memory and redraw changed lines in one terminal flush.
use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    queue,
    terminal::{Clear, ClearType},
};
use futures_util::{Stream, StreamExt};
use std::io::{self, Write};
use tokio::sync::watch;
use unicode_segmentation::UnicodeSegmentation;

use super::state::{File, Mode, Row, State};
use crate::{status, ui};

pub(super) const TITLE: &str = "nsyte browse";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: usize::from(cols.max(1)),
            rows: usize::from(rows.max(1)),
        }
    }

    pub fn page_size(self) -> usize {
        self.rows.saturating_sub(5).max(1)
    }
}

pub(super) use crate::ui::safe_text as clean;

pub(super) struct Frame {
    lines: Vec<String>,
    cursor: Option<(u16, u16)>,
    size: Size,
}

impl Frame {
    pub fn new(size: Size) -> Self {
        Self {
            lines: vec![String::new(); size.rows],
            cursor: None,
            size,
        }
    }

    pub fn put(&mut self, row: usize, line: impl AsRef<str>) {
        if let Some(slot) = self.lines.get_mut(row) {
            *slot = ui::truncate_ansi(line.as_ref(), self.size.cols);
        }
    }

    /// The original browser positions labels with one-based ANSI coordinates.
    /// Return the column after the text so masked input can position its cursor.
    pub fn center(&mut self, row: usize, line: impl AsRef<str>) -> usize {
        self.center_label(row, line.as_ref(), false)
    }

    pub fn center_label(&mut self, row: usize, line: &str, padded: bool) -> usize {
        let width = ui::width(line);
        // The highlight adds a space on each side after centering the label.
        let label_width = width.saturating_sub(usize::from(padded) * 2);
        let indent = (self.size.cols.saturating_sub(label_width) / 2).saturating_sub(1);
        self.put(row, format!("{}{line}", " ".repeat(indent)));
        indent + width
    }

    pub fn cursor(&mut self, row: usize, col: usize) {
        self.cursor = Some((
            col.min(self.size.cols - 1) as u16,
            row.min(self.size.rows - 1) as u16,
        ));
    }

    fn loading(size: Size, status: &str, progress: &str) -> Self {
        let mut frame = Self::new(size);
        let top = (size.rows / 2).saturating_sub(4);
        frame.center(top, ui::cyan(ui::bold(TITLE)));
        frame.center(top + 2, ui::gray(status));
        frame.center(top + 3, ui::green(progress));
        frame
    }
}

pub(super) struct Terminal<'a> {
    pub size: Size,
    input: &'a mut (dyn Stream<Item = io::Result<Event>> + Unpin),
    output: &'a mut dyn Write,
    previous: Option<Frame>,
}

impl<'a> Terminal<'a> {
    pub fn new(
        size: Size,
        input: &'a mut (dyn Stream<Item = io::Result<Event>> + Unpin),
        output: &'a mut dyn Write,
    ) -> Self {
        Self {
            size,
            input,
            output,
            previous: None,
        }
    }

    pub fn draw(&mut self, frame: Frame) -> io::Result<()> {
        let mut out = io::BufWriter::new(&mut self.output);
        let old = self
            .previous
            .as_ref()
            .filter(|prev| prev.size == frame.size);
        if old.is_none() {
            queue!(out, Hide, Clear(ClearType::All))?;
        }
        for (row, line) in frame.lines.iter().enumerate() {
            if old.is_some_and(|prev| *line == prev.lines[row]) {
                continue;
            }
            if old.is_some() || !line.is_empty() {
                queue!(out, MoveTo(0, row as u16), Clear(ClearType::UntilNewLine))?;
                write!(out, "{line}")?;
            }
        }
        if let Some((x, y)) = frame.cursor {
            queue!(out, MoveTo(x, y), Show)?;
        } else if old.is_some_and(|prev| prev.cursor.is_some()) {
            queue!(out, Hide)?;
        }
        out.flush()?;
        self.previous = Some(frame);
        Ok(())
    }

    /// One-time reveal on the alternate screen. Never retain an nsec in the frame cache.
    pub fn reveal(&mut self, top: usize, nsec: &str) -> io::Result<()> {
        self.previous = None;
        let out = &mut self.output;
        queue!(out, MoveTo(0, top as u16))?;
        write!(out, "nsec: ")?;
        for (i, part) in nsec.as_bytes().chunks(self.size.cols - 6).enumerate() {
            queue!(out, MoveTo(6, (top + i) as u16))?;
            out.write_all(part)?;
        }
        out.flush()
    }

    pub fn loading(&mut self, status: &str, progress: &str) -> io::Result<()> {
        self.draw(Frame::loading(self.size, status, progress))
    }

    /// Keep resize and cancellation responsive during relay discovery and login.
    pub async fn wait<T>(
        &mut self,
        status: &str,
        progress: &str,
        future: impl Future<Output = T>,
    ) -> Result<T> {
        let (_tx, rx) = watch::channel(progress.to_owned());
        self.wait_with_progress(status, rx, future).await
    }

    pub async fn wait_with_progress<T>(
        &mut self,
        status: &str,
        mut progress: watch::Receiver<String>,
        future: impl Future<Output = T>,
    ) -> Result<T> {
        tokio::pin!(future);
        loop {
            self.loading(status, &progress.borrow_and_update())?;
            tokio::select! {
                biased;
                result = &mut future => return Ok(result),
                key = self.next() => {
                    if matches!(key?, Some(KeyCode::Char('q') | KeyCode::Esc)) {
                        return Err(crate::Exit(0).into());
                    }
                }
                Ok(()) = progress.changed() => {}
            }
        }
    }

    /// None signals a resize. Ignore releases and mouse/trackpad sequences.
    pub async fn next(&mut self) -> Result<Option<KeyCode>> {
        loop {
            match self.input.next().await.transpose()?.ok_or(crate::Exit(0))? {
                Event::Resize(w, h) => {
                    self.size = Size::new(w, h);
                    return Ok(None);
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.modifiers.contains(KeyModifiers::CONTROL) {
                        if matches!(key.code, KeyCode::Char('c' | 'd')) {
                            return Err(crate::Exit(0).into());
                        }
                    } else if !key
                        .modifiers
                        .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
                    {
                        return Ok(Some(key.code));
                    }
                }
                _ => {}
            }
        }
    }
}

fn symbol(server: bool, index: usize) -> String {
    if server {
        ui::server_color(index, ui::server_symbol(index))
    } else {
        ui::relay_color(
            index,
            if index.is_multiple_of(2) {
                ui::RELAY_SYMBOL
            } else {
                ui::RELAY_SYMBOL_ALT
            },
        )
    }
}

fn header(state: &State, width: usize) -> String {
    let identity = if state.npub.len() > 18 {
        format!(
            "[{}...{}]",
            &state.npub[..12],
            &state.npub[state.npub.len() - 6..]
        )
    } else {
        format!("[{}]", state.npub)
    };
    let title = format!(
        "{} {}{}",
        ui::cyan(ui::bold(TITLE)),
        ui::green(identity),
        ui::yellow(format!(" • {}", clean(&state.site)))
    );
    let space = width.saturating_sub(ui::width(&title) + 3);
    let legend = legend(state, space);
    format!("{title} {}", ui::gray(ui::truncate_ansi(&legend, space)))
}

/// Deno measures the colored symbols in UTF-16 units before wrapping the
/// legend in gray. Keep a safe cut point before the ellipsis so clipping
/// never splits a symbol's ANSI codes or a grapheme in a host name.
fn legend(state: &State, limit: usize) -> String {
    let mut legend = String::new();
    let mut used = 0;
    let mut cut = 0;
    for (server, nodes) in [(false, &state.relays), (true, &state.servers)] {
        for (index, node) in nodes.iter().enumerate() {
            let endpoint = ui::display_url(node);
            let host = endpoint
                .split_once("://")
                .map_or(endpoint.as_str(), |(_, host)| host);
            let mark = symbol(server, index);
            let parts = (!legend.is_empty())
                .then_some(" ")
                .into_iter()
                .chain([mark.as_str(), " "])
                .chain(host.graphemes(true).take(15));
            for part in parts {
                used += part.encode_utf16().count();
                if used > limit {
                    legend.truncate(cut);
                    legend.push_str("...");
                    return legend;
                }
                legend.push_str(part);
                if used + 3 <= limit {
                    cut = legend.len();
                }
            }
        }
    }
    legend
}

fn sides(left: &str, right: &str, width: usize) -> String {
    let room = width.saturating_sub(ui::width(right) + 2);
    if room == 0 {
        return ui::truncate_ansi(right, width);
    }
    let left = ui::truncate_ansi(left, room);
    let spaces = " ".repeat(room + 1 - ui::width(&left));
    format!("{left}{spaces}{right}")
}

fn key(label: &str, help: &str) -> String {
    format!("{} {help}", ui::gray(label))
}

fn footer(state: &State, width: usize) -> String {
    let mut status = state.status.clone();
    let keys = match &state.mode {
        Mode::Detail => vec![key("Any key", "Back to list")],
        Mode::AuthMenu => {
            let auth = [
                key("1", "Private Key (hex)"),
                key("2", "Private Key (nsec)"),
                key("3", "NostrBunker (nbunksec)"),
                key("ESC", "Cancel"),
            ];
            if ui::width(&auth.join(" │ ")) > width {
                vec![
                    key("1", "hex"),
                    key("2", "nsec"),
                    key("3", "nbunksec"),
                    key("ESC", "Cancel"),
                ]
            } else {
                auth.into()
            }
        }
        Mode::AuthInput { prompt, value } => {
            let mut labels = vec![ui::yellow(prompt), key("ESC", "Cancel")];
            if !value.is_empty() {
                labels.push(ui::gray(format!("[{}]", "•".repeat(value.chars().count()))));
            }
            labels
        }
        Mode::Confirm(value) => {
            let mut labels = vec![ui::red("Type 'yes' to confirm"), key("ESC", "Cancel")];
            if !value.is_empty() {
                labels.push(ui::yellow(format!("[{value}]")));
            }
            labels
        }
        Mode::List | Mode::Filter => {
            if matches!(state.mode, Mode::Filter) {
                status = ui::cyan("Filter: ");
            } else if !state.filter.is_empty() && ui::strip_ansi(&status).starts_with("Ready") {
                status = ui::cyan(format!("Filtered: {}", state.filter));
            }
            let count = if state.selected.is_empty() {
                String::new()
            } else {
                format!(" [{}]", state.selected.len())
            };
            let toggle = if state.selected_only {
                "View All"
            } else {
                "View Selected"
            };
            let back = if state.multiple_sites {
                "Sites"
            } else {
                "Quit"
            };
            let mut keys = vec![
                key("↑↓", "Navigate"),
                key("←→", "Pages"),
                key("SPACE", "Select"),
                key("s", &format!("{toggle}{count}")),
            ];
            if !state.selected.is_empty() {
                keys.push(key("a", "Deselect all"));
            }
            keys.extend([
                key("ENTER", "Details"),
                key("/", "Filter"),
                key("DEL", "Delete"),
                key("i", "Identity"),
                key("q", back),
            ]);
            if ui::width(&keys.join(" │ ")) + ui::width(&status) + 2 > width {
                let clear = if state.selected.is_empty() {
                    ""
                } else {
                    " a Clear"
                };
                keys = vec![format!(
                    "↑↓ ←→ SPACE{count} s{clear} ENTER / Filter DEL i q {back}"
                )];
            }
            keys
        }
    };
    let left = keys.join(" │ ");
    if ui::width(&left) + ui::width(&status) + 2 > width
        && !matches!(state.mode, Mode::List | Mode::Filter)
    {
        left
    } else {
        sides(&left, &status, width)
    }
}

fn path_line(state: &State, page: &[Row], tree_col: usize, width: usize) -> String {
    if matches!(state.mode, Mode::Filter) {
        return ui::cyan(format!("Filter: {}_", state.filter));
    }
    if matches!(state.mode, Mode::Confirm(_)) {
        return ui::red(if width < 68 {
            "Delete entire site manifest?"
        } else {
            "Warning: Deletes entire site manifest(s), including unselected files."
        });
    }
    if matches!(state.mode, Mode::AuthMenu | Mode::AuthInput { .. }) {
        return state.status.clone();
    }
    let path = page
        .first()
        .and_then(|row| row.path.rsplit_once('/'))
        .map_or("/".into(), |(dir, _)| format!("/{dir}"));
    let mut left = ui::gray(format!("[{path}]", path = clean(&path)));
    if !state.filter.is_empty() {
        left.push_str(&ui::cyan(format!(" (filtered: {})", state.filter)));
    }
    let remaining = tree_col.saturating_sub(ui::width(&left));
    if remaining > 0 && !page.is_empty() {
        left.push_str(&ui::gray(format!("{}┐", "─".repeat(remaining))));
    }
    let files = state
        .rows
        .iter()
        .filter_map(|row| row.index.map(|i| &state.files[i]));
    let relay = status::propagation(
        false,
        state.relays.len(),
        files.clone().map(|file| file.relays.len()),
    );
    let server = status::propagation(
        true,
        state.servers.len(),
        files.map(|file| file.servers.len()),
    );
    sides(&left, &format!("R:{relay} S:{server}"), width)
}

fn indicators(nodes: &[String], present: &[String], server: bool, width: usize) -> String {
    let mut out = String::new();
    for (index, node) in nodes.iter().enumerate() {
        if present.contains(node) {
            out.push_str(&symbol(server, index));
        }
    }
    out.push_str(&" ".repeat(width.saturating_sub(present.len())));
    out
}

/// Preserve the selection indicator even on terminals with color disabled.
/// The marker replaces the space directly before the item name.
pub(super) fn highlight(text: &str, focus: bool, marker_at: usize) -> String {
    let mut styled = if focus {
        ui::white(ui::bg_magenta(text))
    } else {
        ui::black(ui::bg_bright_magenta(text))
    };
    if styled == text {
        styled.replace_range(marker_at..marker_at + 1, if focus { ">" } else { "*" });
    }
    styled
}

fn file_row(state: &State, row: &Row, focus: bool, widths: [usize; 2], cols: usize) -> String {
    let name = row.display_name();
    let Some(index) = row.index else {
        let indent = " ".repeat(widths[0] + widths[1] + 2);
        return format!("{indent}{}", ui::gray(format!("{}{name}/", row.prefix())));
    };
    let file = &state.files[index];
    let relay = indicators(&state.relays, &file.relays, false, widths[0]);
    let server = indicators(&state.servers, &file.servers, true, widths[1]);
    let sources = format!("{relay} {server}");
    let hash = format!(" [{}]", ui::truncate_hash(&clean(&file.hash)));
    let selected = state.selected.contains(&file.path);
    let deleting = state.deleting.contains(&file.path);
    if (focus || selected) && !deleting {
        let text = format!("{sources} {}{name}{hash}", row.prefix());
        // The original row padding includes the indicator color sequences.
        // Wide file names must still fit within the actual terminal columns.
        let used = text.encode_utf16().count().max(ui::width(&text));
        let padded = format!("{text}{}", " ".repeat(cols.saturating_sub(used)));
        return highlight(&padded, focus, sources.len());
    }
    let sources = if deleting {
        ui::red(ui::strip_ansi(&sources))
    } else {
        sources
    };
    let name = if deleting || file.ignored {
        ui::red(name)
    } else {
        ui::white(name)
    };
    format!(
        "{sources} {}{name}{}",
        ui::gray(row.prefix()),
        ui::gray(hash)
    )
}

fn details(state: &State, file: &File, height: usize) -> Vec<String> {
    let mut lines = vec![
        ui::bold("File Details"),
        String::new(),
        format!("{} {}", ui::gray("Path:"), clean(&file.path)),
        format!("{} {}", ui::gray("SHA256:"), clean(&file.hash)),
        format!("{} {}", ui::gray("Event ID:"), clean(&file.event.id)),
    ];
    if file.event.created_at != 0 {
        lines.push(format!(
            "{} {}",
            ui::gray("Created:"),
            ui::timestamp(file.event.created_at)
        ));
    }
    lines.push(String::new());
    for (server, label, nodes, present) in [
        (false, "Found on Relays:", &state.relays, &file.relays),
        (true, "Available on Servers:", &state.servers, &file.servers),
    ] {
        if !present.is_empty() {
            lines.push(ui::bold(label));
            for (index, node) in nodes.iter().enumerate() {
                if present.contains(node) {
                    lines.push(format!(
                        "  {} {}",
                        symbol(server, index),
                        ui::display_url(node)
                    ));
                }
            }
            lines.push(String::new());
        }
    }
    lines.push(ui::bold("Event JSON:"));
    lines.push(String::new());
    if lines.len() < height {
        let json = serde_json::to_string_pretty(file.event.as_ref()).unwrap_or_default();
        let digits = json.lines().count().to_string().len();
        for (index, line) in json.lines().take(height - lines.len()).enumerate() {
            let number = ui::gray(format!("{:>digits$} │", index + 1));
            lines.push(format!("{number} {}", ui::highlight_json(&clean(line))));
        }
    }
    lines
}

pub(super) fn browser(state: &State, size: Size) -> Frame {
    let mut frame = Frame::new(size);
    let rule = ui::gray("─".repeat(size.cols));
    frame.put(0, header(state, size.cols));
    frame.put(1, &rule);
    if let (Mode::Detail, Some(file)) = (&state.mode, state.current()) {
        for (i, line) in details(state, file, size.page_size())
            .iter()
            .take(size.page_size())
            .enumerate()
        {
            frame.put(2 + i, line);
        }
    } else {
        let start = state.page_start(size);
        let page = &state.rows[start..(start + size.page_size()).min(state.rows.len())];
        let widths = state.files.iter().fold([3, 3], |[r, s], file| {
            [r.max(file.relays.len()), s.max(file.servers.len())]
        });
        let path = path_line(state, page, widths[0] + widths[1] + 2, size.cols);
        frame.put(2, &path);
        if matches!(state.mode, Mode::Filter) {
            frame.cursor(2, ui::width(&path).saturating_sub(1));
        }
        for (i, row) in page.iter().enumerate() {
            frame.put(
                3 + i,
                file_row(state, row, start + i == state.focus, widths, size.cols),
            );
        }
    }
    frame.put(size.rows.saturating_sub(2), rule);
    frame.put(size.rows - 1, footer(state, size.cols));
    frame
}
