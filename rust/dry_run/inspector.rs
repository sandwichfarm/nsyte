//! Interactive inspector for the unsigned deployment events.

use super::Preview;
use crate::{files::path_order, ui};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

const PRIORITY: &[&str] = &[
    "d",
    "path",
    "server",
    "relay",
    "title",
    "description",
    "source",
    "client",
    "k",
    "web",
];

struct Group<'a> {
    name: &'a str,
    tags: Vec<&'a [String]>,
    expanded: bool,
}

fn group_tags(tags: &[Vec<String>]) -> Vec<Group<'_>> {
    let mut groups = HashMap::new();
    for tag in tags {
        if let Some(name) = tag.first() {
            let group = groups.entry(name.as_str()).or_insert_with(|| Group {
                name,
                tags: Vec::new(),
                expanded: false,
            });
            group.tags.push(tag.as_slice());
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    let priority = |name| {
        PRIORITY
            .iter()
            .position(|&s| s == name)
            .unwrap_or(PRIORITY.len())
    };
    groups.sort_by(|a, b| {
        priority(a.name)
            .cmp(&priority(b.name))
            .then_with(|| path_order(a.name, b.name))
    });
    groups
}

impl Group<'_> {
    fn label(&self) -> String {
        let n = self.tags.len();
        let (one, many) = match self.name {
            "path" => (" file hash", " file hashes"),
            "relay" => (" relay", " relays"),
            "server" => (" server", " servers"),
            "k" => (" kind", " kinds"),
            "web" => (" handler", " handlers"),
            _ => ("", ""),
        };
        let noun = if n == 1 { one } else { many };
        let icon = if self.expanded { "▾" } else { "▸" };
        format!(
            "{icon} {} {}",
            ui::safe_text(self.name),
            ui::dim(format!("({n}{noun})"))
        )
    }
}

fn format_tag(tag: &[String], width: usize) -> String {
    match tag {
        [] => String::new(),
        [key, path, hash, ..] if key == "path" => format!(
            "{}{}{}",
            ui::green(ui::safe_text(path)),
            ui::dim(" → "),
            ui::yellow(ui::safe_text(&ui::truncate_hash(hash)))
        ),
        [_, value] => ui::green(ui::safe_text(value)),
        [_, values @ ..] => {
            let value = ui::safe_text(&values.join(", "));
            if value.encode_utf16().count() > width {
                // The original inspector measures strings in UTF-16 code units.
                let prefix: Vec<_> = value.encode_utf16().take(width.saturating_sub(3)).collect();
                ui::green(format!("{}...", String::from_utf16_lossy(&prefix)))
            } else {
                ui::green(value)
            }
        }
    }
}

enum Action {
    Quit,
    Redraw,
    Ignore,
}

struct Inspector<'a> {
    events: &'a [Preview<'a>],
    selected_event: usize,
    /// None means the event list. Some(empty) represents an event with no tags.
    groups: Option<Vec<Group<'a>>>,
    selected_group: usize,
}

impl<'a> Inspector<'a> {
    fn new(events: &'a [Preview<'a>]) -> Self {
        Self {
            events,
            selected_event: 0,
            groups: None,
            selected_group: 0,
        }
    }

    fn handle(&mut self, input: Event) -> Action {
        let key = match input {
            Event::Resize(..) => return Action::Redraw,
            Event::Key(key) if key.kind != KeyEventKind::Release => key,
            _ => return Action::Ignore,
        };
        use KeyCode::*;
        // In raw mode crossterm decodes a line feed as Ctrl+J. Both LF and
        // CR select an item, while a plain lowercase j moves the selection.
        let code = match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, Char('c')) => return Action::Quit,
            (KeyModifiers::CONTROL, Char('j' | 'm')) => Enter,
            (KeyModifiers::NONE, code) => code,
            _ => return Action::Ignore,
        };
        match code {
            Char('q') => return Action::Quit,
            Up | Char('k') | Down | Char('j') => {
                let (index, len) = match &self.groups {
                    Some(groups) => (&mut self.selected_group, groups.len()),
                    None => (&mut self.selected_event, self.events.len()),
                };
                if matches!(code, Up | Char('k')) {
                    *index = index.saturating_sub(1);
                } else {
                    *index = (*index + 1).min(len.saturating_sub(1));
                }
            }
            Enter => {
                if let Some(groups) = &mut self.groups {
                    if let Some(group) = groups.get_mut(self.selected_group) {
                        group.expanded = !group.expanded;
                    }
                } else if let Some(event) = self.events.get(self.selected_event) {
                    self.groups = Some(group_tags(&event.template.tags));
                }
            }
            Esc | Backspace if self.groups.is_some() => {
                self.groups = None;
                self.selected_group = 0;
            }
            Char('e' | 'c') if self.groups.is_some() => {
                for group in self.groups.iter_mut().flatten() {
                    group.expanded = code == Char('e');
                }
            }
            _ => return Action::Ignore,
        }
        Action::Redraw
    }

    fn render(&self, out: &mut dyn Write, cols: usize, rows: usize) -> io::Result<()> {
        let (title, info) = if self.groups.is_some() {
            let event = &self.events[self.selected_event];
            let t = event.template;
            let content = if t.content.is_empty() {
                "(empty)".to_owned()
            } else {
                format!("{} chars", t.content.encode_utf16().count())
            };
            (
                event.label.as_str(),
                format!(
                    "Kind: {}  |  Tags: {}  |  Content: {content}",
                    t.kind,
                    t.tags.len()
                ),
            )
        } else {
            (
                "Event Inspector",
                format!("{} event(s) would be published:", self.events.len()),
            )
        };
        write!(
            out,
            "\x1b[?25l\x1b[2J\x1b[H\x1b[1;1H{} {}",
            ui::yellow(ui::bold("[DRY RUN]")),
            ui::cyan(ui::bold(title))
        )?;
        write!(
            out,
            "\x1b[2;1H{}",
            ui::dim("─".repeat(cols.saturating_sub(2).min(60)))
        )?;
        write!(out, "\x1b[3;1H{}", ui::dim(info))?;

        let mut row = 5;
        let footer: &[&str] = if let Some(groups) = &self.groups {
            let last = rows.saturating_sub(4);
            for (i, group) in groups.iter().enumerate() {
                if row >= last {
                    break;
                }
                write_item(out, row, &group.label(), self.selected_group == i)?;
                row += 1;
                if group.expanded {
                    // Reserve space for the footer before counting hidden tags.
                    // On short screens the available height can fall below zero.
                    let visible = group.tags.len().min(last.saturating_sub(row + 2));
                    let overflow = group.tags.len() - visible;
                    for tag in &group.tags[..visible] {
                        write!(
                            out,
                            "\x1b[{row};1H    {}",
                            format_tag(tag, cols.saturating_sub(6))
                        )?;
                        row += 1;
                    }
                    if overflow > 0 {
                        write!(
                            out,
                            "\x1b[{row};1H{}",
                            ui::dim(format!("    ... and {overflow} more"))
                        )?;
                        row += 1;
                    }
                }
            }
            row += 1;
            &[
                "↑↓ navigate  ",
                "Enter expand/collapse  ",
                "e expand all  ",
                "c collapse all  ",
                "Esc back  ",
                "q quit",
            ]
        } else {
            for (i, event) in self.events.iter().enumerate() {
                write_item(out, row, &event.label, self.selected_event == i)?;
                write!(
                    out,
                    "{}",
                    ui::dim(format!(" ({} tags)", event.template.tags.len()))
                )?;
                row += 1;
            }
            row += 2;
            &["↑↓ navigate  ", "Enter select  ", "q quit"]
        };
        write!(out, "\x1b[{};1H", row.max(rows.saturating_sub(1)))?;
        for hint in footer {
            write!(out, "{}", ui::dim(hint))?;
        }
        out.flush()
    }
}

fn write_item(out: &mut dyn Write, row: usize, label: &str, selected: bool) -> io::Result<()> {
    if selected {
        write!(
            out,
            "\x1b[{row};1H{}{}",
            ui::cyan("▸ "),
            ui::white(ui::bold(label))
        )
    } else {
        write!(out, "\x1b[{row};1H  {}", ui::white(label))
    }
}

fn prompt(out: &mut dyn Write, input: &mut dyn BufRead) -> io::Result<bool> {
    writeln!(
        out,
        "{}",
        ui::dim("  Press Enter to open the event inspector, or Ctrl+C to exit...")
    )?;
    out.flush()?;
    Ok(input.read_line(&mut String::new())? > 0)
}

pub(super) fn open(events: &[Preview<'_>]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if !prompt(&mut out, &mut io::stdin().lock())? {
        return Ok(());
    }

    let _guard = ui::TerminalGuard::enter()?;
    let mut inspector = Inspector::new(events);
    loop {
        let (cols, rows) = terminal::size()?;
        inspector.render(&mut out, cols.into(), rows.into())?;
        loop {
            match inspector.handle(event::read()?) {
                Action::Quit => return Ok(()),
                Action::Redraw => break,
                Action::Ignore => continue,
            }
        }
    }
}

#[cfg(test)]
mod tests;
