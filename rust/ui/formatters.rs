use super::{Mode, bold, cyan, dim, gray, green, magenta, mode, red, white, width, yellow};
use crate::relay::Receipt;
use chrono::{Local, TimeZone};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub fn title(text: impl AsRef<str>) -> String {
    bold(cyan(text))
}

pub fn section_header(text: impl AsRef<str>) -> String {
    bold(magenta(text))
}

pub fn summary_title(text: &str, success: bool) -> String {
    if success { green(text) } else { yellow(text) }
}

/// Short form used by log messages. Leave strings alone if shortening would not save space.
pub fn truncate(input: &str) -> String {
    if input.chars().count() <= 11 {
        input.to_owned()
    } else {
        format!("{}...", input.chars().take(8).collect::<String>())
    }
}

/// Show both ends of a hash in the browser, bunker and status screens.
pub fn truncate_hash(input: &str) -> String {
    let count = input.chars().count();
    if count <= 16 {
        return input.to_owned();
    }
    let head: String = input.chars().take(8).collect();
    let tail: String = input.chars().skip(count - 8).collect();
    format!("{head}...{tail}")
}

pub fn file_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", name)) => white(name),
        Some((directory, name)) => format!("{}{}", gray(format!("{directory}/")), white(name)),
        None => white(path),
    }
}

/// Binary file sizes, rounded half up to match JavaScript's toFixed(1).
pub fn size(bytes: u64) -> String {
    let (unit, label) = match bytes {
        0..1024 => return format!("{bytes} B"),
        1024..1_048_576 => (1024, "KB"),
        1_048_576..1_073_741_824 => (1_048_576, "MB"),
        _ => (1_073_741_824, "GB"),
    };
    let tenths = (u128::from(bytes) * 10 + unit / 2) / unit;
    format!("{}.{} {label}", tenths / 10, tenths % 10)
}

pub fn optional_size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| gray("unknown size"), size)
}

pub fn duration(ms: i64) -> String {
    match ms {
        ..1000 => format!("{ms}ms"),
        1000..60_000 => {
            let seconds = ms as f64 / 1000.;
            // Only a fractional part of 0.25 or 0.75 can represent an exact binary half-tenth.
            let rounded = if ms % 500 == 250 {
                seconds + 0.05
            } else {
                seconds
            };
            format!("{rounded:.1}s")
        }
        60_000..3_600_000 => format!("{}m {}s", ms / 60_000, ms / 1000 % 60),
        _ => format!("{}h {}m", ms / 3_600_000, ms / 60_000 % 60),
    }
}

pub fn file_status(status: &str) -> String {
    match status.to_ascii_lowercase().as_str() {
        "new" => green("New"),
        "unchanged" => gray("Unchanged"),
        "modified" => yellow("Modified"),
        "deleted" => red("Deleted"),
        _ => status.to_owned(),
    }
}

pub fn percentage(value: usize, total: usize) -> String {
    if total == 0 {
        return "0%".to_owned();
    }
    let percent = (value as f64 / total as f64 * 100.).round() as usize;
    let text = format!("{percent}%");
    match percent {
        90.. => green(text),
        60.. => yellow(text),
        _ => red(text),
    }
}

pub fn success_ratio(success: usize, total: usize) -> String {
    let text = format!("{success}/{total} ({})", percentage(success, total));
    if success == total {
        green(text)
    } else if success == 0 {
        red(text)
    } else {
        yellow(text)
    }
}

pub fn relay_list(relays: &[String]) -> String {
    format_relays(relays, mode())
}

fn format_relays(relays: &[String], mode: Mode) -> String {
    if mode == Mode::NonInteractive {
        return relays.join(", ");
    }
    let limit = if mode == Mode::Debug {
        relays.len()
    } else {
        relays.len().min(3)
    };
    let mut list = relays[..limit]
        .iter()
        .map(cyan)
        .collect::<Vec<_>>()
        .join(", ");
    if relays.len() > limit {
        list.push_str(&format!(
            " and {} more",
            yellow((relays.len() - limit).to_string())
        ));
    }
    list
}

pub fn file_summary(new: usize, unchanged: usize, deleted: usize) -> String {
    format_files(new, unchanged, deleted, mode())
}

fn format_files(new: usize, unchanged: usize, deleted: usize, mode: Mode) -> String {
    if mode == Mode::NonInteractive {
        return format!("{new} new, {unchanged} unchanged, {deleted} to delete");
    }
    let mut parts = Vec::new();
    if new != 0 {
        parts.push(format!("{} new", green(new.to_string())))
    }
    if unchanged != 0 {
        parts.push(format!("{} unchanged", gray(unchanged.to_string())))
    }
    if deleted != 0 {
        parts.push(format!("{} to delete", red(deleted.to_string())))
    }
    if parts.is_empty() {
        "No files".into()
    } else {
        parts.join(", ")
    }
}

/// Align each column to its widest visible cell and leave the last one unpadded.
pub fn table(rows: &[Vec<String>], indent: usize) -> String {
    let mut widths: Vec<usize> = Vec::new();
    for row in rows {
        if row.len() > widths.len() {
            widths.resize(row.len(), 0);
        }
        for (column, cell) in widths.iter_mut().zip(row) {
            *column = (*column).max(width(cell));
        }
    }
    let indent = " ".repeat(indent);
    rows.iter()
        .map(|row| {
            let mut line = indent.clone();
            for (index, cell) in row.iter().enumerate() {
                line.push_str(cell);
                if index + 1 < row.len() {
                    line.push_str(&" ".repeat(widths[index] - width(cell) + 2));
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn relay_publish_results(receipts: &[Receipt]) -> String {
    format_receipts(receipts, mode())
}

fn format_receipts(receipts: &[Receipt], mode: Mode) -> String {
    if receipts.is_empty() {
        return "No relay results available".to_owned();
    }
    if mode == Mode::NonInteractive {
        return receipts
            .iter()
            .map(|r| {
                let status = if r.ok { "ok" } else { "failed" };
                let mut line = format!("{}: {status}", r.relay);
                if !r.message.is_empty() {
                    line.push_str(&format!(" ({})", r.message));
                }
                line
            })
            .collect::<Vec<_>>()
            .join(", ");
    }
    let rows = receipts
        .iter()
        .map(|r| {
            let (mark, detail) = if r.ok {
                (green("✓"), green("accepted"))
            } else {
                (
                    red("✗"),
                    red(if r.message.is_empty() {
                        "rejected"
                    } else {
                        &r.message
                    }),
                )
            };
            vec![mark, r.relay.clone(), detail]
        })
        .collect::<Vec<_>>();
    table(&rows, 0)
}

/// Insertion-ordered server results as (server, success, total).
pub fn server_results(results: &[(&str, usize, usize)]) -> String {
    format_servers(results, mode())
}

fn format_servers(results: &[(&str, usize, usize)], mode: Mode) -> String {
    if results.is_empty() {
        return "No server results available".to_owned();
    }
    if mode == Mode::NonInteractive {
        return results
            .iter()
            .map(|(server, success, total)| {
                let pct = (*success as f64 / *total as f64 * 100.).round();
                format!("{server}: {success}/{total} ({pct}%)")
            })
            .collect::<Vec<_>>()
            .join(", ");
    }
    let rows = results
        .iter()
        .map(|&(server, success, total)| {
            let status = if success == total {
                green("✓")
            } else if success == 0 {
                red("✗")
            } else {
                yellow("!")
            };
            vec![status, server.to_owned(), success_ratio(success, total)]
        })
        .collect::<Vec<_>>();
    table(&rows, 0)
}

pub fn config_value(label: &str, value: impl Into<Value>, default: bool) -> String {
    config_line(label, value.into(), default)
}

fn config_line(label: &str, value: Value, default: bool) -> String {
    let text = match value {
        Value::Bool(true) => green("true"),
        Value::Bool(false) => red("false"),
        Value::Number(n) => yellow(n.to_string()),
        Value::Array(values) => {
            if values.is_empty() {
                gray("none")
            } else {
                values
                    .iter()
                    .map(|v| v.as_str().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        Value::String(s) if s == "none" => gray(s),
        Value::String(s) => cyan(s),
        other => cyan(other.to_string()),
    };
    let marker = if default {
        dim(" (default)")
    } else {
        String::new()
    };
    format!("{label:<34}: {text}{marker}")
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
const MONTH: u64 = 30 * DAY;
const YEAR: u64 = 365 * DAY;

fn relative(diff: u64) -> String {
    for (unit, name) in [
        (YEAR, "year"),
        (MONTH, "month"),
        (WEEK, "week"),
        (DAY, "day"),
        (HOUR, "hour"),
        (MINUTE, "minute"),
    ] {
        if diff >= unit {
            let n = diff / unit;
            let plural = if n == 1 { "" } else { "s" };
            return format!("{n} {name}{plural} ago");
        }
    }
    "just now".to_owned()
}

pub fn age(unix_seconds: u64) -> String {
    relative(crate::now().saturating_sub(unix_seconds))
}

pub fn manifest_age(id: &str, timestamp: u64) -> String {
    format!("{id} ({})", age(timestamp))
}

pub fn timestamp(unix_seconds: u64) -> String {
    timestamp_at(unix_seconds, crate::now())
}

fn timestamp_at(unix_seconds: u64, now: u64) -> String {
    let diff = now.saturating_sub(unix_seconds);
    if diff >= YEAR {
        return Local
            .timestamp_opt(unix_seconds as i64, 0)
            .single()
            .map_or_else(
                || "Invalid Date".into(),
                |date| date.format("%b %-d, %Y, %I:%M %p").to_string(),
            );
    }
    if (DAY..2 * DAY).contains(&diff) {
        return "yesterday".to_owned();
    }
    if unix_seconds > now {
        return format!("-{} hours ago", (unix_seconds - now).div_ceil(HOUR));
    }
    relative(diff)
}

// Keep punctuation and whitespace exactly as entered, even on partial JSON lines.
static JSON_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:[^"\\]|\\(?s:.))*(?:"|\\?$)|-?[0-9][0-9.eE+-]*|[a-z]+|[{}\[\]:,]"#).unwrap()
});

pub fn highlight_json(json: &str) -> String {
    let mut result = String::new();
    let mut pos = 0;
    for token in JSON_TOKEN.find_iter(json) {
        result.push_str(&json[pos..token.start()]);
        pos = token.end();
        let text = token.as_str();
        let colored = match text.as_bytes()[0] {
            b'"' if json[pos..].trim_start().starts_with(':') => cyan(text),
            b'"' => green(text),
            b'0'..=b'9' | b'-' => yellow(text),
            _ if matches!(text, "true" | "false") => magenta(text),
            b'a'..=b'z' if text != "null" => text.to_owned(),
            _ => gray(text),
        };
        result.push_str(&colored);
    }
    result.push_str(&json[pos..]);
    result
}

pub fn line_numbers(text: &str, start_line: usize) -> String {
    let max = start_line.saturating_add(text.matches('\n').count());
    let digits = max.to_string().len();
    text.split('\n')
        .enumerate()
        .map(|(index, line)| {
            let n = start_line.saturating_add(index);
            format!("{} {line}", gray(format!("{n:>digits$} │")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests;
