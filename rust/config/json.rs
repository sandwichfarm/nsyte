//! Translate serde's common parse failures into the original CLI diagnostics.
//! V8 reports zero-based offsets in UTF-16 code units, serde reports UTF-8 bytes.
use serde_json::Value;

pub(super) fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|error| diagnostic(text, error))
}

fn diagnostic(text: &str, error: serde_json::Error) -> String {
    let details = error.to_string();
    let reason = details.split(" at line ").next().unwrap();
    let mut offset = if error.is_eof() {
        text.len()
    } else {
        let start = text
            .split_inclusive('\n')
            .take(error.line() - 1)
            .map(str::len)
            .sum::<usize>();
        (start + error.column()).saturating_sub(1).min(text.len())
    };
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = text[..offset].trim_end();
    let message = match reason {
        "EOF while parsing an object" | "key must be a string" if before.ends_with('{') => {
            "Expected property name or '}' in JSON"
        }
        "EOF while parsing a value" if before.ends_with(',') && in_object(before) => {
            "Expected double-quoted property name in JSON"
        }
        "key must be a string" => "Expected double-quoted property name in JSON",
        "trailing comma" if text[offset..].starts_with('}') => {
            "Expected double-quoted property name in JSON"
        }
        "EOF while parsing an object" if before.ends_with('"') && !before.contains(':') => {
            "Expected ':' after property name in JSON"
        }
        "expected `:`" => "Expected ':' after property name in JSON",
        "expected `,` or `}`" | "EOF while parsing an object" => {
            "Expected ',' or '}' after property value in JSON"
        }
        "EOF while parsing a list" if before.ends_with('[') => {
            return "Unexpected end of JSON input".into();
        }
        "expected `,` or `]`" | "EOF while parsing a list" => {
            "Expected ',' or ']' after array element in JSON"
        }
        "EOF while parsing a string" => "Unterminated string in JSON",
        "trailing characters" => "Unexpected non-whitespace character after JSON",
        "invalid escape" => "Bad escaped character in JSON",
        reason if reason.starts_with("control character") => {
            "Bad control character in string literal in JSON"
        }
        "EOF while parsing a value" if before.ends_with('.') => {
            "Unterminated fractional number in JSON"
        }
        "EOF while parsing a value" if before.ends_with('-') => {
            "No number after minus sign in JSON"
        }
        "EOF while parsing a value" if before.ends_with(['e', 'E']) => {
            "Exponent part is missing a number in JSON"
        }
        "EOF while parsing a value" => return "Unexpected end of JSON input".into(),
        "expected value" | "expected ident" | "trailing comma" => return unexpected(text, offset),
        _ => return details,
    };
    let prefix = &text[..offset];
    let position = prefix.encode_utf16().count();
    let line = prefix.replace("\r\n", "\n").matches(['\n', '\r']).count() + 1;
    let column = prefix
        .rsplit(['\n', '\r'])
        .next()
        .unwrap()
        .encode_utf16()
        .count()
        + 1;
    format!("{message} at position {position} (line {line} column {column})")
}

/// A trailing comma at EOF can belong to an object or an array. Delimiters in
/// quoted strings and already closed children must not affect that decision.
fn in_object(prefix: &str) -> bool {
    let mut stack = Vec::new();
    let mut quoted = false;
    let mut chars = prefix.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            '{' | '[' if !quoted => stack.push(c),
            '}' | ']' if !quoted => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.last() == Some(&'{')
}

fn unexpected(text: &str, offset: usize) -> String {
    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
        return format!("\"{text}\" is not valid JSON");
    }
    // Never echo a credential or a terminal escape from a malformed config.
    if crate::ui::redact(text) != text || text.contains('\x1b') {
        return format!(
            "Unexpected token in JSON at position {}",
            text[..offset].encode_utf16().count()
        );
    }
    let token = text[offset..].chars().next().unwrap_or_default();
    let chars: Vec<_> = text.encode_utf16().collect();
    let pos = text[..offset].encode_utf16().count();
    let (a, b) = if chars.len() <= 20 {
        (0, chars.len())
    } else {
        (pos.saturating_sub(10), (pos + 10).min(chars.len()))
    };
    let left = if a == 0 { "" } else { "..." };
    let right = if b == chars.len() { "" } else { "..." };
    let snippet = String::from_utf16_lossy(&chars[a..b]);
    format!("Unexpected token '{token}', {left}\"{snippet}\"{right} is not valid JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_escapes_only_hide_delimiters_inside_strings() {
        // The escaped quote keeps both closing delimiters inside the title.
        assert!(in_object(r#"{"title":"a\"]}","#));
        assert!(!in_object(r#"{"relays":["[draft] {x}","#));
        // A stray backslash outside a string cannot escape the array opener.
        assert!(!in_object(r#"{"relays":\["ws://localhost","#));
    }

    #[test]
    fn malformed_config_cannot_replay_terminal_escape_sequences() {
        assert_eq!(
            parse("\x1b[31mnot-json").unwrap_err(),
            "Unexpected token in JSON at position 0"
        );
    }

    #[test]
    fn v8_syntax_diagnostics_use_javascript_locations() {
        for (text, expected) in [
            (
                "{",
                "Expected property name or '}' in JSON at position 1 (line 1 column 2)",
            ),
            (
                "{ invalid",
                "Expected property name or '}' in JSON at position 2 (line 1 column 3)",
            ),
            (
                r#"{"relays":[], "servers":[],}"#,
                "Expected double-quoted property name in JSON at position 27 (line 1 column 28)",
            ),
            (
                r#"{"relays": [],"#,
                "Expected double-quoted property name in JSON at position 14 (line 1 column 15)",
            ),
            (
                "{\n   \"ä💻\":1,\n }",
                "Expected double-quoted property name in JSON at position 15 (line 3 column 2)",
            ),
            (
                r#"{"relays": "ä💻", "servers":[],}"#,
                "Expected double-quoted property name in JSON at position 31 (line 1 column 32)",
            ),
            (
                r#"{"a":1,b}"#,
                "Expected double-quoted property name in JSON at position 7 (line 1 column 8)",
            ),
            (
                r#"{"a""#,
                "Expected ':' after property name in JSON at position 4 (line 1 column 5)",
            ),
            (
                r#"{"title":"Site""#,
                "Expected ',' or '}' after property value in JSON at position 15 (line 1 column 16)",
            ),
            (
                r#"{"title":"[draft] {x}","#,
                "Expected double-quoted property name in JSON at position 23 (line 1 column 24)",
            ),
            (
                r#"{"a" 1}"#,
                "Expected ':' after property name in JSON at position 5 (line 1 column 6)",
            ),
            (
                r#"{"a": 1"#,
                "Expected ',' or '}' after property value in JSON at position 7 (line 1 column 8)",
            ),
            (
                r#"{"a": true "b": 2}"#,
                "Expected ',' or '}' after property value in JSON at position 11 (line 1 column 12)",
            ),
            (
                "[1 2]",
                "Expected ',' or ']' after array element in JSON at position 3 (line 1 column 4)",
            ),
            (
                "[1",
                "Expected ',' or ']' after array element in JSON at position 2 (line 1 column 3)",
            ),
            (
                "[]!",
                "Unexpected non-whitespace character after JSON at position 2 (line 1 column 3)",
            ),
            ("[1,]", "Unexpected token ']', \"[1,]\" is not valid JSON"),
            (
                "not-json",
                "Unexpected token 'o', \"not-json\" is not valid JSON",
            ),
            ("NaN", "\"NaN\" is not valid JSON"),
            (
                "0.",
                "Unterminated fractional number in JSON at position 2 (line 1 column 3)",
            ),
            (
                "1e",
                "Exponent part is missing a number in JSON at position 2 (line 1 column 3)",
            ),
            (
                "-",
                "No number after minus sign in JSON at position 1 (line 1 column 2)",
            ),
            (
                "\"abc",
                "Unterminated string in JSON at position 4 (line 1 column 5)",
            ),
            (
                "\"a\nb\"",
                "Bad control character in string literal in JSON at position 2 (line 1 column 3)",
            ),
            (
                r#""\x""#,
                "Bad escaped character in JSON at position 2 (line 1 column 3)",
            ),
            (
                r#"{"relays": [oops], "servers":[]}"#,
                r#"Unexpected token 'o', ..."relays": [oops], "se"... is not valid JSON"#,
            ),
        ] {
            assert_eq!(parse(text).unwrap_err(), expected, "{text}");
        }
        for text in ["", " ", "[", "[1,", "tru", "{\"a\":"] {
            assert_eq!(parse(text).unwrap_err(), "Unexpected end of JSON input");
        }
        assert!(
            parse(r#"{"foo":"\"[", "z":{},"#)
                .unwrap_err()
                .starts_with("Expected double-quoted")
        );
        assert!(parse("01").is_err());
        assert!(parse("😃").is_err());
        assert!(parse(r#""\u😃""#).is_err());
        assert!(
            parse("bunker://demo?secret=private")
                .unwrap_err()
                .starts_with("Unexpected token in JSON")
        );
    }
}
