use std::{fmt::Write as _, path::Path};

use serde_json::Value;

use super::{Editor, Field, Picker, Role, as_text};
use crate::{
    config::validation::Issue,
    ui::{
        bg_black, bg_magenta, bold, cyan, dim, gray, green, italic, red, truncate_ansi, white,
        width, yellow,
    },
};

const CLEAR: &str = "\x1b[2J\x1b[H";

/// Never allow a config value to emit cursor-control sequences.
pub(super) fn safe(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn at(frame: &mut String, row: usize, col: usize, text: &str) {
    let _ = write!(frame, "\x1b[{};{}H{text}", row.max(1), col.max(1));
}

pub(super) fn error(path: &Path, error: &anyhow::Error, missing: bool) -> String {
    let divider = red("━".repeat(80));
    let message = if missing {
        format!(
            "{}\r\n\r\n{}",
            red(format!(
                "Config file not found: {}",
                safe(&path.to_string_lossy())
            )),
            yellow("Run 'nsyte init' to create a new project configuration")
        )
    } else {
        red(format!("Failed to read config file: {error}"))
    };
    format!(
        "{CLEAR}{divider}\r\n{}\r\n{divider}\r\n\r\n{message}\r\n\r\n{}",
        red(bold("  Configuration Error")),
        gray("Exiting in 3 seconds...")
    )
}

pub(super) fn validation(issues: &[Issue]) -> String {
    let divider = yellow("━".repeat(80));
    let mut frame = format!(
        "{CLEAR}{divider}\r\n{}\r\n{divider}\r\n\r\n{}\r\n\r\n",
        yellow(bold("  Configuration Validation Issues")),
        yellow("The following validation issues were found:")
    );
    for issue in issues {
        let _ = write!(frame, "{}\r\n", red(format!("  • {}", issue.message)));
    }
    let _ = write!(
        frame,
        "\r\n{}\r\n\r\n{}",
        cyan("Opening editor to fix these issues..."),
        gray("Starting in 3 seconds...")
    );
    frame
}

impl Field {
    fn display_key(&self, len: usize) -> String {
        let depth = self.key.matches('.').count();
        let extra = usize::from(self.role != Role::Field);
        let name = match self.role {
            Role::AddItem | Role::AddProperty => "+",
            _ => self.key.rsplit('.').next().unwrap(),
        };
        let key = format!("{}{}", "  ".repeat(depth + extra), safe(name));
        format!("{key:len$}")
    }

    fn display_value(&self, value: &Value, expanded: bool, selected: bool) -> String {
        match self.role {
            Role::AddItem => return "<Add new item>".into(),
            Role::AddProperty => return "<Add new property>".into(),
            _ => {}
        }
        let mut text = match value {
            Value::Array(values) => format!("[{} item{}]", values.len(), plural(values.len())),
            Value::Object(_) if self.key.contains('.') || matches!(self.role, Role::Item(_)) => {
                return "{...}".to_owned();
            }
            Value::Object(object) => format!("{{{} field{}}}", object.len(), plural(object.len())),
            Value::Null => return "<empty>".into(),
            Value::Number(n) if n.as_f64() == Some(0.0) => return "<empty>".into(),
            Value::String(s) if s.is_empty() => return "<empty>".into(),
            _ => return safe(&as_text(value)),
        };
        if expanded {
            text.push_str(" (expanded)");
        } else if selected {
            text.push_str(" (press ENTER to expand)");
        }
        text
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl Editor {
    fn help(&self) -> &'static str {
        if self.editing.is_some() {
            "ESC Cancel • ENTER Save • BACKSPACE Delete"
        } else if !self.expanded.is_empty() {
            "↑/↓ Navigate • ENTER Edit/Expand • DEL Delete • ESC Collapse all • s Save • q Quit"
        } else if self.show_help {
            "↑/↓ Navigate • ENTER Edit/Expand • s Save • r Reset • h Hide help • q Quit"
        } else {
            "↑/↓ Navigate • ENTER Edit/Expand • s Save • h Help • q Quit"
        }
    }

    fn line(&self, field: &Field, index: usize, key_len: usize, blink: bool) -> String {
        let selected = self.selected == index;
        let editing = selected && self.editing.is_some();
        let value = self.config.pointer(&field.pointer).unwrap();
        let mut line = if selected { cyan("▶ ") } else { "  ".into() };
        let key = field.display_key(key_len);
        let key = if selected {
            cyan(bold(key))
        } else if field.role == Role::AddItem {
            green(key)
        } else {
            gray(key)
        };
        let _ = write!(line, "{key} : ");
        let text = if let Some(input) = self.editing.as_ref().filter(|_| selected) {
            format!("{}{}", safe(input), if blink { "_" } else { "" })
        } else {
            field.display_value(value, self.expanded.contains(&field.pointer), selected)
        };
        let text = if selected {
            white(bold(text))
        } else if value.is_null()
            || value == ""
            || value == false
            || value.as_f64() == Some(0.0)
            || value.as_array().is_some_and(Vec::is_empty)
        {
            gray(italic(text))
        } else {
            white(text)
        };
        line.push_str(&text);
        if field.editable(value) && !editing {
            line.push_str(&gray(" (editable)"));
        }
        if field.pointer == "/bunkerPubkey" {
            line.push_str(&yellow(" [bunker]"));
        }
        line
    }

    pub(super) fn render(&self, cols: usize, rows: usize, blink: bool) -> String {
        let mut frame = CLEAR.to_owned();
        let title = "nsyte config";
        at(&mut frame, 1, 1, &bg_magenta(white(" ".repeat(cols))));
        at(
            &mut frame,
            2,
            cols.saturating_sub(title.len()) / 2,
            &bg_magenta(white(bold(title))),
        );
        let path = format!("Config: {}", safe(&self.path.to_string_lossy()));
        let padded = format!("{path}{}", " ".repeat(cols.saturating_sub(width(&path))));
        at(&mut frame, 3, 1, &gray(truncate_ansi(&padded, cols)));
        let desc = self.fields.get(self.selected).and_then(Field::description);
        let available = rows.saturating_sub(10);
        let visible = if desc.is_some() {
            available * 4 / 5
        } else {
            available
        };
        let start = self.selected.saturating_sub(visible / 2);
        let key_len = self
            .fields
            .iter()
            .map(|f| width(&f.key))
            .max()
            .unwrap_or_default()
            .min(cols / 2);
        for (i, field) in self.fields.iter().enumerate().skip(start).take(visible) {
            let row = 5 + i - start;
            let line = self.line(field, i, key_len, blink);
            at(&mut frame, row, 1, &truncate_ansi(&line, cols));
            if self.selected == i
                && let Some(desc) = &desc
            {
                at(
                    &mut frame,
                    row + 1,
                    1,
                    &gray(truncate_ansi(&format!("     {desc}"), cols)),
                );
            }
        }
        let footer = rows.saturating_sub(4);
        at(&mut frame, footer, 1, &dim("─".repeat(cols)));
        let changed = "* Unsaved changes";
        let status_width = if self.changed {
            cols.saturating_sub(changed.len() + 3)
        } else {
            cols
        };
        at(
            &mut frame,
            footer + 1,
            1,
            &truncate_ansi(&self.status, status_width),
        );
        if self.changed {
            at(
                &mut frame,
                footer + 1,
                cols.saturating_sub(changed.len() + 1),
                &yellow(changed),
            );
        }
        at(
            &mut frame,
            footer + 2,
            1,
            &gray(truncate_ansi(self.help(), cols)),
        );
        if let Some(picker) = &self.picker {
            picker.render(&mut frame, cols, rows, blink);
        }
        frame
    }
}

impl Picker {
    fn render(&self, frame: &mut String, cols: usize, rows: usize, blink: bool) {
        let width = cols.saturating_sub(10).clamp(6, 60);
        let count = self.options.len().min(rows.saturating_sub(10).max(1));
        let height = if self.manual.is_some() { 8 } else { count + 6 };
        let x = cols.saturating_sub(width) / 2;
        let y = rows.saturating_sub(height) / 2;
        let rule = "─".repeat(width - 2);
        let mut row = |r: usize, content: String| {
            let len = width - 4;
            let content = truncate_ansi(&content, len);
            let spaces = " ".repeat(len.saturating_sub(crate::ui::width(&content)));
            at(
                frame,
                y + r,
                x,
                &bg_black(white(format!("│ {content}{spaces} │"))),
            );
        };
        row(1, cyan(bold("Select Bunker")));
        if let Some(input) = &self.manual {
            row(3, white("Enter npub:"));
            row(4, green(format!("{input}{}", if blink { "_" } else { "" })));
            row(5, String::new());
            row(6, gray("ENTER Confirm • ESC Cancel"));
        } else {
            let offset = self.selected.saturating_sub(count - 1);
            for (i, (name, _)) in self.options.iter().enumerate().skip(offset).take(count) {
                let name = truncate_ansi(name, width - 6);
                row(
                    3 + i - offset,
                    if i == self.selected {
                        bg_magenta(white(format!(" {name} ")))
                    } else {
                        white(name)
                    },
                );
            }
            row(count + 4, gray("↑/↓ Navigate • ENTER Select • ESC Cancel"));
            at(
                frame,
                y + count + 3,
                x,
                &bg_black(white(format!("├{rule}┤"))),
            );
        }
        at(frame, y, x, &bg_black(white(format!("┌{rule}┐"))));
        at(frame, y + 2, x, &bg_black(white(format!("├{rule}┤"))));
        at(
            frame,
            y + height - 1,
            x,
            &bg_black(white(format!("└{rule}┘"))),
        );
    }
}
