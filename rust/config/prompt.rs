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
    Confirm(bool),
}

impl Mode {
    fn label(self, question: &str) -> String {
        let mut label = format!("{}{}", yellow("? "), bold(question));
        if let Self::Confirm(default) = self {
            label.push_str(&dim(if default { " (Y/n)" } else { " (y/N)" }));
        }
        label
    }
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
            Right => {
                if self.cursor == self.text.len() {
                    self.complete();
                } else {
                    self.cursor += self.text[self.cursor..].chars().next().unwrap().len_utf8();
                    self.selected = None;
                }
            }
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
            Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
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

    fn confirmation(&self) -> Option<bool> {
        match self.text.to_ascii_lowercase().as_str() {
            "" => Some(self.mode == Mode::Confirm(true)),
            "y" | "yes" => Some(true),
            "n" | "no" => Some(false),
            _ => None,
        }
    }

    fn answer(&mut self, label: &str) -> String {
        let shown = match self.mode {
            Mode::Select => green(self.options[self.selected.unwrap()]),
            Mode::Confirm(_) => match self.confirmation() {
                Some(true) => green("Yes"),
                Some(false) => green("No"),
                None => underline(self.text.as_str()),
            },
            Mode::Text | Mode::Secret => {
                if self.selected.is_some() {
                    self.complete();
                }
                green(self.visible(self.text.len()))
            }
        };
        format!("{label} {} {shown}", bright_blue("›"))
    }

    fn option_line(&self, index: usize, option: &str) -> String {
        let selected = self.selected == Some(index);
        // Select leaves the chosen label at the terminal's default intensity.
        // Suggestions instead underline the choice and color its typed prefix.
        if self.mode == Mode::Select && selected {
            return format!("{} {option}", bright_blue("❯"));
        }
        let (prefix, rest) = option.split_at(self.text.len());
        let name = if prefix.is_empty() {
            dim(rest)
        } else {
            format!("{}{}", bright_blue(prefix), dim(rest))
        };
        if selected {
            format!("{} {}", bright_blue("❯"), underline(name))
        } else {
            format!("  {name}")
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
            } else if matches!(self.mode, Mode::Confirm(_)) {
                let suffix = match self.text.to_ascii_lowercase().as_str() {
                    "y" => "es",
                    "ye" => "s",
                    "n" => "o",
                    _ => "",
                };
                line.push_str(&dim(suffix));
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
            let item = self.option_line(i, option);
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

fn ask<'a>(question: &str, options: &'a [&'a str], mode: Mode) -> Result<Prompt<'a>> {
    check_terminal()?;
    let _raw = RawMode::enter()?;
    let _guard = RestoreCursor;
    let mut output = io::stdout().lock();
    if mode == Mode::Select {
        execute!(output, Hide)?;
    }
    let label = mode.label(question);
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
                let answer = prompt.answer(&label);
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
    Ok(ask(question, options, Mode::Select)?.selected.unwrap())
}

pub(crate) fn secret(question: &str) -> Result<Zeroizing<String>> {
    Ok(ask(question, &[], Mode::Secret)?.text)
}

pub(crate) fn input(question: &str, suggestions: &[&str]) -> Result<String> {
    Ok(ask(question, suggestions, Mode::Text)?
        .text
        .trim()
        .to_owned())
}

pub(crate) fn confirm(question: &str, default: bool) -> Result<bool> {
    loop {
        if let Some(answer) = ask(question, &[], Mode::Confirm(default))?.confirmation() {
            return Ok(answer);
        }
        eprintln!("{}", red(format!("{}Invalid answer.", bold("✘ "))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::strip_ansi;
    use crossterm::event::{KeyCode::*, KeyEvent};

    // The snapshots preserve SGR boundaries so a blue label cannot pass as a
    // blue chevron. With NO_COLOR the same keystrokes must render plain text.
    fn expected_style(ansi: &str) -> String {
        if bright_blue("x") == "x" {
            strip_ansi(ansi)
        } else {
            ansi.to_owned()
        }
    }

    fn assert_frame(p: &Prompt<'_>, question: &str, frame: &str, cursor: &str) {
        let expected = expected_style(frame) + cursor;
        assert_eq!(p.draw(&p.mode.label(question), 132), (expected, 0));
    }

    #[test]
    fn select_colors_only_the_chevron_and_dims_the_other_choices() {
        let mut p = Prompt::new(Mode::Select, &["alpha", "beta", "gamma"]);
        assert_frame(
            &p,
            "Choose?",
            concat!(
                "\x1b[33m? \x1b[39m\x1b[1mChoose?\x1b[22m\r\n",
                "\x1b[94m❯\x1b[39m alpha\r\n",
                "  \x1b[2mbeta\x1b[22m\r\n",
                "  \x1b[2mgamma\x1b[22m"
            ),
            "\r\x1b[3A\x1b[1G",
        );
        p.key(Down);
        assert_frame(
            &p,
            "Choose?",
            concat!(
                "\x1b[33m? \x1b[39m\x1b[1mChoose?\x1b[22m\r\n",
                "  \x1b[2malpha\x1b[22m\r\n",
                "\x1b[94m❯\x1b[39m beta\r\n",
                "  \x1b[2mgamma\x1b[22m"
            ),
            "\r\x1b[3A\x1b[1G",
        );
        assert_eq!(
            p.answer(&p.mode.label("Choose?")),
            expected_style(
                "\x1b[33m? \x1b[39m\x1b[1mChoose?\x1b[22m \x1b[94m›\x1b[39m \x1b[32mbeta\x1b[39m"
            )
        );
    }

    #[test]
    fn suggestion_prefix_and_highlight_have_distinct_styles() {
        let mut p = Prompt::new(Mode::Text, &["https://a", "https://b", "ws://c"]);
        p.key(Down);
        assert_frame(
            &p,
            "Input:",
            concat!(
                "\x1b[33m? \x1b[39m\x1b[1mInput:\x1b[22m \x1b[94m›\x1b[39m ",
                "\x1b[4m\x1b[24m\x1b[2mhttps://a\x1b[22m\r\n",
                "\x1b[94m❯\x1b[39m \x1b[4m\x1b[2mhttps://a\x1b[22m\x1b[24m\r\n",
                "  \x1b[2mhttps://b\x1b[22m\r\n",
                "  \x1b[2mws://c\x1b[22m"
            ),
            "\r\x1b[3A\x1b[12G",
        );
        for key in [Char('h'), Down, Down] {
            p.key(key);
        }
        assert_frame(
            &p,
            "Input:",
            concat!(
                "\x1b[33m? \x1b[39m\x1b[1mInput:\x1b[22m \x1b[94m›\x1b[39m ",
                "\x1b[4mh\x1b[24m\x1b[2mttps://b\x1b[22m\r\n",
                "  \x1b[94mh\x1b[39m\x1b[2mttps://a\x1b[22m\r\n",
                "\x1b[94m❯\x1b[39m \x1b[4m\x1b[94mh\x1b[39m\x1b[2mttps://b\x1b[22m\x1b[24m"
            ),
            "\r\x1b[2A\x1b[13G",
        );
        assert_eq!(
            p.answer("Input:"),
            expected_style("Input: \x1b[94m›\x1b[39m \x1b[32mhttps://b\x1b[39m")
        );
        assert_eq!(p.text.as_str(), "https://b");
    }

    #[test]
    fn confirm_previews_suffix_and_displays_normalized_answers() {
        let mut p = Prompt::new(Mode::Confirm(true), &[]);
        let label = p.mode.label("Okay?");
        let yes = expected_style(
            "\x1b[33m? \x1b[39m\x1b[1mOkay?\x1b[22m\x1b[2m (Y/n)\x1b[22m \x1b[94m›\x1b[39m \x1b[32mYes\x1b[39m",
        );
        assert_eq!(p.answer(&label), yes);
        p.key(Char('y'));
        assert_frame(
            &p,
            "Okay?",
            concat!(
                "\x1b[33m? \x1b[39m\x1b[1mOkay?\x1b[22m\x1b[2m (Y/n)\x1b[22m ",
                "\x1b[94m›\x1b[39m \x1b[4my\x1b[24m\x1b[2mes\x1b[22m"
            ),
            "\r\x1b[18G",
        );
        assert_eq!(p.answer(&label), yes);
        p.key(Char('e'));
        assert!(strip_ansi(&p.draw(&label, 132).0).contains("yes"));
        p.key(Char('s'));
        assert_eq!(p.answer(&label), yes);
        let mut p = Prompt::new(Mode::Confirm(false), &[]);
        let label = p.mode.label("Okay?");
        let no = expected_style(
            "\x1b[33m? \x1b[39m\x1b[1mOkay?\x1b[22m\x1b[2m (y/N)\x1b[22m \x1b[94m›\x1b[39m \x1b[32mNo\x1b[39m",
        );
        assert_eq!(p.answer(&label), no);
        p.key(Char('N'));
        assert!(strip_ansi(&p.draw(&label, 132).0).contains("No"));
        assert_eq!(p.answer(&label), no);
        p.key(Char('x'));
        assert_eq!(p.confirmation(), None);
        assert_eq!(
            p.answer("?"),
            expected_style("? \x1b[94m›\x1b[39m \x1b[4mNx\x1b[24m")
        );
        p.key(Backspace);
        p.key(Char('o'));
        assert_eq!(p.answer(&label), no);
    }

    #[test]
    fn secret_is_masked_in_both_editing_and_answer_lines() {
        let mut p = Prompt::new(Mode::Secret, &[]);
        p.key(Char('a'));
        p.key(Char('b'));
        assert_frame(
            &p,
            "Secret:",
            "\x1b[33m? \x1b[39m\x1b[1mSecret:\x1b[22m \x1b[94m›\x1b[39m \x1b[4m**\x1b[24m",
            "\r\x1b[15G",
        );
        assert_eq!(
            p.answer("?"),
            expected_style("? \x1b[94m›\x1b[39m \x1b[32m**\x1b[39m")
        );
    }

    #[test]
    fn menu_shortcuts_are_literal_text_and_cursor_bounds_are_stable() {
        let mut p = Prompt::new(Mode::Text, &[]);
        for key in [Left, Backspace, Delete, Char('\x1b'), Char('\n')] {
            p.key(key);
            assert_eq!(p.cursor, 0);
            assert!(p.text.is_empty());
        }
        for c in "up8down2".chars() {
            p.key(Char(c));
        }
        p.key(Delete);
        assert_eq!(p.text.as_str(), "up8down2");
        assert_eq!(p.cursor, p.text.len());
        p.key(Home);
        p.key(Left);
        p.key(Backspace);
        assert_eq!(p.cursor, 0);
        p.key(Delete);
        assert_eq!(p.text.as_str(), "p8down2");
        p.key(Right);
        assert_eq!(p.cursor, 1);
    }

    #[test]
    fn menu_snapshot_matches_with_colors_disabled_and_forced() {
        for force in ["", "1"] {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "config::prompt::tests::select_colors_only_the_chevron_and_dims_the_other_choices"])
                .env("NO_COLOR", "1")
                .env("FORCE_COLOR", force)
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success(), "{report}");
            assert!(report.contains("1 passed"), "{report}");
        }
    }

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
        for (next, previous) in [('n', 'p'), ('d', 'u'), ('2', '8')] {
            p.key(Char(next));
            assert_eq!(p.selected, Some(1));
            p.key(Char(previous));
            assert_eq!(p.selected, Some(0));
        }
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
        assert!(rows > 0);
        assert!(screen.contains("https://ax"));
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
        assert!(frame.contains("***"));
        assert!(!frame.contains("abλ"));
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
        let modified = KeyEvent::new(Char('a'), KeyModifiers::CONTROL);
        assert_eq!(key_code(Event::Key(modified)).unwrap(), Some(Char('a')));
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
