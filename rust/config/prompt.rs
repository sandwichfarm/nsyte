//! Single-line prompts and suggestion lists used by setup and by the editor
//! while its alternate screen is suspended.
use std::io::{self, IsTerminal, Write};

use anyhow::{Result, ensure};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal,
};
use zeroize::Zeroizing;

use crate::{
    Exit,
    ui::{RawMode, bold, bright_blue, dim, green, red, truncate_ansi, underline, width, yellow},
};

#[derive(PartialEq, Copy, Clone)]
enum Mode {
    Select,
    Text,
    Secret,
}

struct Prompt<'a> {
    mode: Mode,
    options: &'a [&'a str],
    selected: Option<usize>,
    text: Zeroizing<String>,
    cursor: usize,
}

impl<'a> Prompt<'a> {
    fn new(mode: Mode, options: &'a [&'a str]) -> Self {
        Self {
            mode,
            options,
            selected: (mode == Mode::Select).then_some(0),
            text: Zeroizing::new(String::new()),
            cursor: 0,
        }
    }

    fn matches(&self) -> impl Iterator<Item = (usize, &'a str)> + '_ {
        self.options
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, s)| s.starts_with(self.text.as_str()))
    }

    fn navigate(&mut self, forward: bool) {
        let options: Vec<_> = self.matches().map(|(i, _)| i).collect();
        if options.is_empty() {
            return;
        }
        let current = options.iter().position(|&i| self.selected == Some(i));
        let next = match (forward, current) {
            (true, Some(i)) => (i + 1) % options.len(),
            (true, None) => 0,
            (false, Some(i)) if i > 0 => i - 1,
            _ => options.len() - 1,
        };
        self.selected = Some(options[next]);
    }

    fn complete(&mut self) {
        if self.selected.is_none() {
            self.navigate(true);
        }
        if let Some(i) = self.selected.take() {
            *self.text = self.options[i].to_owned();
            self.cursor = self.text.len();
        }
    }

    fn key(&mut self, key: KeyCode) {
        use KeyCode::*;
        match key {
            Up => self.navigate(false),
            Down => self.navigate(true),
            Char('n' | 'd' | '2') if self.mode == Mode::Select => self.navigate(true),
            Char('p' | 'u' | '8') if self.mode == Mode::Select => self.navigate(false),
            _ if self.mode == Mode::Select => {}
            Tab => self.complete(),
            Right if self.cursor == self.text.len() => self.complete(),
            Left | Backspace if self.cursor > 0 => {
                self.cursor = self.text[..self.cursor]
                    .char_indices()
                    .next_back()
                    .unwrap()
                    .0;
                if key == Backspace {
                    self.text.remove(self.cursor);
                }
                self.selected = None;
            }
            Right | Delete if self.cursor < self.text.len() => {
                if key == Delete {
                    self.text.remove(self.cursor);
                } else {
                    self.cursor += self.text[self.cursor..].chars().next().unwrap().len_utf8();
                }
                self.selected = None;
            }
            Home => self.cursor = 0,
            End => self.cursor = self.text.len(),
            Char(c) if !c.is_control() => {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                self.selected = None;
            }
            _ => {}
        }
    }

    fn visible(&self, end: usize) -> String {
        if self.mode == Mode::Secret {
            "*".repeat(self.text[..end].chars().count())
        } else {
            self.text[..end].to_owned()
        }
    }

    /// Keep the cursor on the input line as the suggestion list changes.
    fn draw(&self, label: &str, cols: usize) -> (String, usize) {
        let mut line = label.to_owned();
        let mut cursor_col = 0;
        if self.mode != Mode::Select {
            line.push_str(&format!(" {} ", bright_blue("›")));
            cursor_col = width(&line) + width(&self.visible(self.cursor));
            line.push_str(&underline(self.visible(self.text.len())));
            if let Some(selected) = self.selected {
                line.push_str(&dim(&self.options[selected][self.text.len()..]));
            }
        }
        let mut last_row = width(&line).saturating_sub(1) / cols;
        let mut start = self.matches();
        let offset = self
            .selected
            .and_then(|i| self.matches().position(|(idx, _)| idx == i))
            .unwrap_or(0)
            .saturating_sub(9);
        for (i, option) in start.by_ref().skip(offset).take(10) {
            let item = if self.selected == Some(i) {
                bright_blue(format!("❯ {option}"))
            } else {
                format!("  {option}")
            };
            line.push_str("\r\n");
            line.push_str(&truncate_ansi(&item, cols));
            last_row += 1;
        }
        let cursor_row = (cursor_col / cols).min(last_row);
        line.push_str(&rewind(last_row - cursor_row));
        line.push_str(&format!("\x1b[{}G", cursor_col % cols + 1));
        (line, cursor_row)
    }
}

fn rewind(rows: usize) -> String {
    if rows == 0 {
        "\r".into()
    } else {
        format!("\r\x1b[{rows}A")
    }
}

struct RestoreCursor;
impl Drop for RestoreCursor {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), Show);
    }
}

pub(crate) fn check_terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Project setup requires an interactive terminal"
    );
    Ok(())
}

/// Ignore key-up notifications and allow the caller to redraw on resize.
pub(super) fn key_code(event: Event) -> Result<Option<KeyCode>> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                return Err(Exit(130).into());
            }
            Ok(Some(key.code))
        }
        _ => Ok(None),
    }
}

fn ask<'a>(question: &str, options: &'a [&'a str], mode: Mode, hint: &str) -> Result<Prompt<'a>> {
    check_terminal()?;
    let _raw = RawMode::enter()?;
    let _guard = RestoreCursor;
    let mut output = io::stdout().lock();
    if mode == Mode::Select {
        execute!(output, Hide)?;
    }
    let label = format!("{}{}{}", yellow("? "), bold(question), dim(hint));
    let mut prompt = Prompt::new(mode, options);
    let mut previous_rows = 0;
    loop {
        let cols = usize::from(terminal::size()?.0.max(1));
        let (display, rows) = prompt.draw(&label, cols);
        write!(output, "{}\x1b[J{display}", rewind(previous_rows))?;
        output.flush()?;
        previous_rows = rows;
        if let Some(key) = key_code(event::read()?)? {
            if key == KeyCode::Enter {
                let shown = if mode == Mode::Select {
                    options[prompt.selected.unwrap()].to_owned()
                } else {
                    if prompt.selected.is_some() {
                        prompt.complete();
                    }
                    prompt.visible(prompt.text.len())
                };
                let answer = format!("{label} {} {}", bright_blue("›"), green(shown));
                write!(output, "{}\x1b[J{answer}\r\n", rewind(rows))?;
                output.flush()?;
                return Ok(prompt);
            }
            prompt.key(key);
        }
    }
}

pub(crate) fn select(question: &str, options: &[&str]) -> Result<usize> {
    ensure!(!options.is_empty(), "No options available");
    Ok(ask(question, options, Mode::Select, "")?.selected.unwrap())
}

pub(crate) fn secret(question: &str) -> Result<Zeroizing<String>> {
    Ok(ask(question, &[], Mode::Secret, "")?.text)
}

pub(crate) fn input(question: &str, suggestions: &[&str]) -> Result<String> {
    Ok(ask(question, suggestions, Mode::Text, "")?
        .text
        .trim()
        .to_owned())
}

pub(crate) fn confirm(question: &str, default: bool) -> Result<bool> {
    let hint = if default { " (Y/n)" } else { " (y/N)" };
    loop {
        let reply = ask(question, &[], Mode::Text, hint)?.text;
        match reply.to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => eprintln!("{}", red("✘ Invalid answer.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::strip_ansi;
    use crossterm::event::{KeyCode::*, KeyEvent};

    #[test]
    fn selections_wrap_and_allow_cliffy_navigation_shortcuts() {
        let options: Vec<_> = (0..15).map(|i| format!("choice {i}")).collect();
        let names: Vec<_> = options.iter().map(String::as_str).collect();
        let mut p = Prompt::new(Mode::Select, &names);
        p.key(Up);
        assert_eq!(p.selected, Some(14));
        assert!(p.draw("?", 80).0.contains("choice 14"));
        p.key(Down);
        assert_eq!(p.selected, Some(0));
        p.key(Char('n'));
        p.key(Char('8'));
        p.key(Char('z'));
        assert_eq!(p.selected, Some(0));
        assert!(p.text.is_empty());
        assert!(select("none", &[]).is_err());
    }

    #[test]
    fn suggestions_are_filtered_and_completion_is_optional() {
        let mut p = Prompt::new(Mode::Text, &["https://a", "https://b", "ws://local"]);
        p.key(Char('h'));
        p.key(Down);
        assert_eq!(p.selected, Some(0));
        let (screen, _) = p.draw("test", 32);
        assert!(strip_ansi(&screen).contains("https://a"));
        assert!(!screen.contains("ws://local"));
        p.key(Down);
        p.key(Tab);
        assert_eq!(p.text.as_str(), "https://b");
        p.key(Backspace);
        p.key(Right);
        assert_eq!(p.text.as_str(), "https://a");
        p.key(Char('x'));
        p.key(Tab);
        assert_eq!(p.text.as_str(), "https://ax");
        p.key(End);
        let (screen, rows) = p.draw("A long question", 5);
        assert!(rows > 0 && screen.contains("https://ax"));
    }

    #[test]
    fn prompt_handles_wide_characters_and_secret_redaction() {
        let mut p = Prompt::new(Mode::Secret, &[]);
        for key in [
            Char('a'),
            Char('😅'),
            Char('x'),
            Left,
            Delete,
            Home,
            Right,
            Char('b'),
            End,
            Backspace,
            Char('λ'),
            Esc,
        ] {
            p.key(key);
        }
        assert_eq!(p.text.as_str(), "abλ");
        let (frame, _) = p.draw("secret", 80);
        assert!(frame.contains("***") && !frame.contains("abλ"));
        assert_eq!(rewind(2), "\r\x1b[2A");
    }

    #[test]
    fn resize_and_release_never_double_apply_navigation() {
        let key = KeyEvent::new(Down, KeyModifiers::NONE);
        assert_eq!(key_code(Event::Key(key)).unwrap(), Some(Down));
        assert_eq!(
            key_code(Event::Key(KeyEvent {
                kind: KeyEventKind::Release,
                ..key
            }))
            .unwrap(),
            None
        );
        assert_eq!(key_code(Event::Resize(20, 1)).unwrap(), None);
        let interrupted = KeyEvent::new(Char('c'), KeyModifiers::CONTROL);
        assert_eq!(
            key_code(Event::Key(interrupted))
                .unwrap_err()
                .downcast_ref::<Exit>()
                .unwrap()
                .0,
            130
        );
    }
}
