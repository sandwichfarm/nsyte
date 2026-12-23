use rand::Rng;
use regex::Regex;
use std::{env, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

static COLOR: LazyLock<bool> = LazyLock::new(|| {
    env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        || env::var_os("FORCE_COLOR").is_some_and(|value| !value.is_empty())
});

// Reopen the outer style after a nested style uses the same reset code.
fn styled(value: &str, open: &str, close: &str, enabled: bool) -> String {
    if !enabled {
        return value.to_owned();
    }
    let mut result = String::with_capacity(open.len() + value.len() + close.len());
    result.push_str(open);
    if value.contains(close) {
        result.push_str(&value.replace(close, open));
    } else {
        result.push_str(value);
    }
    result.push_str(close);
    result
}

macro_rules! styles {
    ($($name:ident: $open:literal, $close:literal;)*) => {
        $(
            pub fn $name(value: impl AsRef<str>) -> String {
                styled(value.as_ref(), concat!("\x1b[", $open, "m"), concat!("\x1b[", $close, "m"), *COLOR)
            }
        )*
    };
}

styles! {
    bold: 1, 22;
    dim: 2, 22;
    italic: 3, 23;
    underline: 4, 24;
    inverse: 7, 27;
    black: 30, 39;
    red: 31, 39;
    green: 32, 39;
    yellow: 33, 39;
    blue: 34, 39;
    magenta: 35, 39;
    cyan: 36, 39;
    white: 37, 39;
    gray: 90, 39;
    bright_red: 91, 39;
    bright_green: 92, 39;
    bright_yellow: 93, 39;
    bright_blue: 94, 39;
    bright_magenta: 95, 39;
    bright_cyan: 96, 39;
    bg_black: 40, 49;
    bg_blue: 44, 49;
    bg_magenta: 45, 49;
    bg_cyan: 46, 49;
    bg_white: 47, 49;
    bg_bright_magenta: 105, 49;
}

pub const RELAY_SYMBOL: &str = "▲";
pub const RELAY_SYMBOL_ALT: &str = "▼";
pub const SERVER_SYMBOLS: [&str; 5] = ["■", "●", "◆", "★", "▰"];

pub fn server_symbol(index: usize) -> &'static str {
    SERVER_SYMBOLS[index % SERVER_SYMBOLS.len()]
}

pub fn server_color(index: usize, text: impl AsRef<str>) -> String {
    let colors: [fn(&str) -> String; 10] = [
        |s| red(s),
        |s| cyan(s),
        |s| yellow(s),
        |s| green(s),
        |s| magenta(s),
        |s| bright_red(s),
        |s| bright_cyan(s),
        |s| bright_yellow(s),
        |s| bright_green(s),
        |s| bright_magenta(s),
    ];
    colors[index % colors.len()](text.as_ref())
}

pub fn relay_color(index: usize, text: impl AsRef<str>) -> String {
    let colors: [fn(&str) -> String; 10] = [
        |s| cyan(s),
        |s| green(s),
        |s| yellow(s),
        |s| magenta(s),
        |s| blue(s),
        |s| bright_cyan(s),
        |s| bright_green(s),
        |s| bright_yellow(s),
        |s| bright_magenta(s),
        |s| bright_blue(s),
    ];
    colors[index % colors.len()](text.as_ref())
}

pub const HEADER: &str = concat!(
    "\n",
    "                             dP            \n",
    "                             88            \n",
    "88d888b. .d8888b. dP    dP d8888P .d8888b. \n",
    "88'  `88 Y8ooooo. 88    88   88   88ooood8 \n",
    "88    88       88 88.  .88   88   88.  ... \n",
    "dP    dP `88888P' `8888P88   dP   `88888P' \n",
    "                       .88                 \n",
    "                   d8888P                  \n",
);

/// Color the original ASCII banner using a random normal or bright foreground.
pub fn header() -> String {
    header_color(rand::thread_rng().gen_range(0..12))
}

fn header_color(color: usize) -> String {
    if color < 10 {
        server_color(color, HEADER)
    } else if color == 10 {
        blue(HEADER)
    } else {
        bright_blue(HEADER)
    }
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());

/// Keep untrusted single-line names and error details from controlling the terminal.
pub fn safe_text(value: &str) -> String {
    value.replace(char::is_control, "�")
}

/// Display an endpoint without userinfo, query tokens, fragments or terminal
/// controls. Keep the original URL as the request target and lookup key.
pub fn display_url(input: &str) -> String {
    let path = input.split(['?', '#']).next().unwrap();
    if path.contains('@') {
        return "[redacted URL]".into();
    }
    safe_text(super::redact(path))
}

/// Format endpoint lists while preserving their order and hiding credentials.
pub fn display_urls(urls: &[String]) -> String {
    urls.iter()
        .map(|value| display_url(value))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

/// Visible terminal columns, excluding color and cursor sequences.
pub fn width(text: &str) -> usize {
    if text.contains('\x1b') {
        strip_ansi(text).width()
    } else {
        text.width()
    }
}

/// Shorten a styled line without splitting an escape sequence or a grapheme.
pub fn truncate_ansi(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_owned();
    }
    let suffix = if columns >= 4 { "..." } else { "" };
    let mut available = columns - suffix.len();
    let mut result = String::new();
    let mut start = 0;
    for escape in ANSI.find_iter(text) {
        if !copy_columns(&mut result, &text[start..escape.start()], &mut available) {
            start = text.len();
            break;
        }
        result.push_str(escape.as_str());
        start = escape.end();
    }
    copy_columns(&mut result, &text[start..], &mut available);
    if result.contains('\x1b') {
        result.push_str("\x1b[0m");
    }
    result.push_str(suffix);
    result
}

fn copy_columns(out: &mut String, text: &str, available: &mut usize) -> bool {
    for grapheme in text.graphemes(true) {
        let w = grapheme.width();
        if w > *available {
            return false;
        }
        out.push_str(grapheme);
        *available -= w;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_display_hides_credentials_without_changing_request_urls() {
        let urls = [
            "wss://relay.example:443/a?secret=hidden#fragment",
            "https://user:pass@files.example/path",
            "http://localhost:3000/#fragment",
            "ws://localhost/\x1b[2J",
        ]
        .map(String::from);
        assert_eq!(
            display_urls(&urls),
            "wss://relay.example:443/a, [redacted URL], http://localhost:3000/, ws://localhost/�[2J"
        );
        assert_eq!(urls[0], "wss://relay.example:443/a?secret=hidden#fragment");
        assert_eq!(display_url("https://safe.example/@name"), "[redacted URL]");
        assert_eq!(
            display_url("bunker://peer?secret=hidden"),
            "[redacted sensitive log message]"
        );
        assert_eq!(
            display_url("wss://public.example/path"),
            "wss://public.example/path"
        );
        assert_eq!(display_urls(&[]), "");
    }

    #[test]
    fn styles_restore_outer_color_and_respect_no_color() {
        // A fresh process reads the color environment before initializing the palette.
        const CASE: &str = "NSYTE_COLOR_TEST";
        if let Ok(case) = env::var(CASE) {
            assert_eq!(*COLOR, case == "forced");
        } else {
            for (case, force) in [("forced", "1"), ("disabled", "")] {
                let output = std::process::Command::new(env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "ui::style::tests::styles_restore_outer_color_and_respect_no_color",
                    ])
                    .env(CASE, case)
                    .env("NO_COLOR", "1")
                    .env("FORCE_COLOR", force)
                    .output()
                    .unwrap();
                let diagnostic = String::from_utf8_lossy(&output.stdout);
                assert!(output.status.success(), "{diagnostic}");
            }
        }
        assert_eq!(styled("a", "<", ">", false), "a");
        assert_eq!(styled("a", "<", ">", true), "<a>");
        assert_eq!(styled("a>b", "<", ">", true), "<a<b>");
        let examples = [
            (bold("x"), 1, 22),
            (dim("x"), 2, 22),
            (italic("x"), 3, 23),
            (underline("x"), 4, 24),
            (inverse("x"), 7, 27),
            (black("x"), 30, 39),
            (white("x"), 37, 39),
            (gray("x"), 90, 39),
            (bg_black("x"), 40, 49),
            (bg_blue("x"), 44, 49),
            (bg_magenta("x"), 45, 49),
            (bg_cyan("x"), 46, 49),
            (bg_white("x"), 47, 49),
            (bg_bright_magenta("x"), 105, 49),
        ];
        for (result, code, close) in examples {
            assert_eq!(
                result,
                if *COLOR {
                    format!("\x1b[{code}mx\x1b[{close}m")
                } else {
                    "x".into()
                }
            );
        }
        assert_eq!(
            cyan(format!("{}y", red("x"))),
            if *COLOR {
                "\x1b[36m\x1b[31mx\x1b[36my\x1b[39m"
            } else {
                "xy"
            }
        );
    }

    #[test]
    fn source_order_and_banner() {
        for (index, code) in [31, 36, 33, 32, 35, 91, 96, 93, 92, 95]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                server_color(index + 10, "x"),
                styled("x", &format!("\x1b[{code}m"), "\x1b[39m", *COLOR)
            );
        }
        for (index, code) in [36, 32, 33, 35, 34, 96, 92, 93, 95, 94]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                relay_color(index + 10, "x"),
                styled("x", &format!("\x1b[{code}m"), "\x1b[39m", *COLOR)
            );
        }
        assert_eq!((RELAY_SYMBOL, RELAY_SYMBOL_ALT), ("▲", "▼"));
        assert_eq!((0..6).map(server_symbol).collect::<String>(), "■●◆★▰■");
        assert!(HEADER.contains("d8888P"));
        assert_eq!(HEADER.lines().count(), 9);
        assert!(HEADER.starts_with('\n'));
        assert!(HEADER.ends_with('\n'));
        assert!(HEADER.lines().skip(1).all(|line| line.len() == 43));
        for n in 0..12 {
            assert_eq!(strip_ansi(&header_color(n)), HEADER);
        }
        assert_eq!(strip_ansi(&header()), HEADER);
    }

    #[test]
    fn terminal_columns_ignore_escapes_and_preserve_graphemes() {
        assert_eq!(safe_text("a\t\n\x1b\x7f\u{85}日"), "a�����日");
        let line = "\x1b[1;32me\u{301}日🌸\x1b[39m";
        assert_eq!(width(line), 5);
        assert_eq!(truncate_ansi(line, 5), line);
        assert_eq!(truncate_ansi(line, 4), "\x1b[1;32me\u{301}\x1b[0m...");
        assert_eq!(truncate_ansi("abcdef", 3), "abc");
        assert_eq!(truncate_ansi("abcdef", 0), "");
        assert_eq!(truncate_ansi("👩‍💻abcdefgh", 5), "👩‍💻...");
        assert_eq!(truncate_ansi("日a🌸xyz", 4), "...");
        assert_eq!(truncate_ansi("a\x1b[32mabcdef", 5), "a\x1b[32ma\x1b[0m...");
    }
}
