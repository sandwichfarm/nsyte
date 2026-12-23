//! Terminal help uses the same fixed-width, word-wrapped columns as the
//! original CLI. Color escapes are excluded when measuring the columns.
use super::{Args, Command, ROOT, VERSION};
use crate::ui::{bold, bright_blue, bright_magenta, red, width, yellow};

fn argument(usage: &str) -> String {
    usage
        .split_whitespace()
        .map(|arg| {
            let (open, close) = if arg.starts_with('[') {
                ("[", "]")
            } else {
                ("<", ">")
            };
            format!(
                "{}{}{}",
                yellow(open),
                bright_magenta(&arg[1..arg.len() - 1]),
                yellow(close)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn wrap(text: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let last = lines.last_mut().unwrap();
        if last.is_empty() {
            last.push_str(word);
        } else if width(last) + width(word) < 80 {
            last.push(' ');
            last.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    lines
}

struct Row {
    names: String,
    value: String,
    lines: Vec<String>,
    hint: String,
}

fn table(text: &mut String, heading: &str, rows: Vec<Row>, hints: bool) {
    let names = rows.iter().map(|r| width(&r.names)).max().unwrap_or(0);
    let value = rows.iter().map(|r| width(&r.value)).max().unwrap_or(0);
    let desc = rows
        .iter()
        .flat_map(|r| &r.lines)
        .map(|s| width(s))
        .max()
        .unwrap_or(0);
    let hint = rows.iter().map(|r| width(&r.hint)).max().unwrap_or(0);
    text.push_str(&format!("\n{}\n\n", bold(heading)));
    for row in rows {
        for (index, line) in row.lines.iter().enumerate() {
            if index == 0 {
                text.push_str("  ");
                text.push_str(&row.names);
                text.push_str(&" ".repeat(names - width(&row.names) + 2));
                text.push_str(&row.value);
                text.push_str(&" ".repeat(value - width(&row.value) + 2));
                text.push_str(&red(bold("-")));
                text.push(' ');
            } else {
                text.push_str(&" ".repeat(names + value + 8));
            }
            text.push_str(line);
            text.push_str(&" ".repeat(desc - width(line)));
            if hints {
                let info = if index == 0 { row.hint.as_str() } else { "" };
                text.push_str("  ");
                text.push_str(info);
                text.push_str(&" ".repeat(hint - width(info)));
            }
            text.push('\n');
        }
    }
}

pub(super) fn page(command: &Command, path: &str) -> String {
    let mut usage = path.to_owned();
    if !command.usage.is_empty() {
        usage.push(' ');
        usage.push_str(&argument(command.usage));
    }
    let columns = width(&usage).max(VERSION.len());
    let mut text = format!(
        "\n{}   {}{}\n{} {}{}\n\n{}\n\n  {}\n",
        bold("Usage:"),
        bright_magenta(&usage),
        " ".repeat(columns - width(&usage)),
        bold("Version:"),
        yellow(VERSION),
        " ".repeat(columns - VERSION.len()),
        bold("Description:"),
        command.description
    );
    let options = command
        .options()
        .map(|o| {
            let long = bright_blue(format!("--{}", o.name));
            let names = match o.short {
                Some(short) => format!("{}, {long}", bright_blue(format!("-{short}"))),
                None => long,
            };
            let value = o
                .value
                .map(|v| argument(&format!("<{v}>")))
                .unwrap_or_default();
            let hint = o
                .default
                .map(|d| {
                    // Cliffy's inspected defaults retain their own terminal colors.
                    let color = if d.starts_with('"') { 32 } else { 33 };
                    format!("({}\x1b[{color}m{d}\x1b[39m)", bold("Default: "))
                })
                .unwrap_or_default();
            Row {
                names,
                value,
                hint,
                lines: wrap(o.description),
            }
        })
        .collect();
    table(&mut text, "Options:", options, true);
    if !command.children.is_empty() {
        let commands = command
            .children
            .iter()
            .map(|c| Row {
                names: std::iter::once(c.name)
                    .chain(c.aliases.iter().copied())
                    .map(bright_blue)
                    .collect::<Vec<_>>()
                    .join(", "),
                value: argument(c.usage),
                lines: wrap(c.description),
                hint: String::new(),
            })
            .collect();
        table(&mut text, "Commands:", commands, false);
    }
    text
}

pub(super) fn render(args: &Args) -> String {
    let mut path = String::from(ROOT.name);
    let mut command = &ROOT;
    for name in std::iter::once(args.command.as_str()).chain(args.pos(0)) {
        let Some(child) = command.child(name) else {
            break;
        };
        command = child;
        path.push(' ');
        path.push_str(name);
    }
    page(command, &path)
}
