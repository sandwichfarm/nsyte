//! Per-file secret detection. No unredacted value leaves this module.

use std::{
    io::{self, BufRead},
    path::Path,
    sync::LazyLock,
};

use regex::Regex;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{Level, utf16_slice};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Pattern {
    Nsec,
    BunkerSecret,
    BunkerUrl,
    Hex,
    Assignment,
    Pem,
    Entropy,
    DotenvFile,
    KeyFile,
    CredentialsFile,
    Unreadable,
}

pub(super) struct Finding {
    pub pattern: Pattern,
    pub line: usize,
    pub preview: String,
    // Used only to group identical matches. Never shown in the report.
    pub fingerprint: [u8; 32],
}

impl Finding {
    pub fn file(pattern: Pattern) -> Self {
        Self {
            pattern,
            line: 0,
            preview: String::new(),
            fingerprint: [0; 32],
        }
    }

    fn value(pattern: Pattern, line: usize, text: &str) -> Self {
        let preview = match pattern {
            Pattern::Pem => text.to_owned(),
            Pattern::BunkerUrl => {
                let body = &bunker_address(text)["bunker://".len()..];
                format!("bunker://{}", redact(body, false))
            }
            _ => {
                let prefix = ["nbunksec1", "nsec1"]
                    .into_iter()
                    .find(|p| text.starts_with(p))
                    .unwrap_or_default();
                format!("{prefix}{}", redact(&text[prefix.len()..], true))
            }
        };
        Self {
            pattern,
            line,
            preview,
            fingerprint: Sha256::digest(text).into(),
        }
    }
}

fn regex(s: &str) -> Regex {
    Regex::new(s).expect("valid scanner pattern")
}

static NSEC: LazyLock<Regex> =
    LazyLock::new(|| regex(r"nsec1[qpzry9x8gf2tvdw0s3jn54khce6mua7l]{58}"));
static BUNKER_SECRET: LazyLock<Regex> = LazyLock::new(|| regex(r"nbunksec1[a-z0-9]{20,}"));
static BUNKER_URL: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"bunker://[^\p{Z}\t-\r\u{FEFF}"'`<>]+"#));
static HEX: LazyLock<Regex> = LazyLock::new(|| regex(r"(?-u:\b[0-9a-fA-F]{64}\b)"));
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i-u:\b([a-z0-9_]*(?:PRIVATE_KEY|SECRET_KEY|SECRET|API_KEY|API_SECRET|TOKEN|PASSWORD|PASSPHRASE)))["'`]?[\p{Z}\t-\r\u{FEFF}]*[=:][\p{Z}\t-\r\u{FEFF}]*"#,
    )
});
static PEM: LazyLock<Regex> =
    LazyLock::new(|| regex(r"-----BEGIN (?:RSA |EC |DSA |OPENSSH )?PRIVATE KEY-----"));
static ENTROPY: LazyLock<Regex> = LazyLock::new(|| regex(r"[A-Za-z0-9+/=_-]{40,}"));
static KEY_FILE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\.(pem|key|p12|pfx)$"));
static CREDENTIALS_FILE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(credentials|service[_-]?account)\.json$"));

/// Paths appear in verbose output even when no part of the corresponding
/// finding is shown. Never echo a private key embedded in a filename.
pub(super) fn display_path(path: &str) -> String {
    let path = crate::ui::safe_text(path);
    let path = if let Some(prefix) = ASSIGNMENT.find(&path) {
        format!("{}…", &path[..prefix.end()])
    } else {
        path
    };
    let path = BUNKER_URL.replace_all(&path, "bunker://…");
    let path = NSEC.replace_all(&path, "nsec1…");
    let path = BUNKER_SECRET.replace_all(&path, "nbunksec1…");
    HEX.replace_all(&path, |m: &regex::Captures<'_>| redact(&m[0], true))
        .into_owned()
}

pub(super) fn binary_extension(path: &str) -> bool {
    const EXTENSIONS: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "ico", "bmp", "webp", "avif", "tiff", "tif", "woff", "woff2",
        "ttf", "eot", "otf", "wasm", "exe", "dll", "so", "dylib", "zip", "gz", "br", "tar", "7z",
        "rar", "bz2", "xz", "zst", "mp3", "mp4", "ogg", "webm", "wav", "flac", "aac", "m4a", "avi",
        "mov", "mkv", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "sqlite", "db",
        "sqlite3", "map",
    ];
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Show only a short prefix. A tail helps distinguish long keys, but would
/// expose query parameters and assignment suffixes, so those always omit it.
fn redact(value: &str, keep_tail: bool) -> String {
    let len = value.encode_utf16().count();
    if len < 5 {
        return "…".into();
    }
    let head = (len / 6).clamp(1, 6);
    let tail = if keep_tail && len >= 32 {
        (len / 16).min(4)
    } else {
        0
    };
    let mut preview = utf16_slice(value, 0, head);
    preview.push('…');
    if tail > 0 {
        preview.push_str(&utf16_slice(value, len - tail, tail));
    }
    preview
}

fn bunker_address(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or_default()
}

/// The entropy pattern only matches ASCII. Counting bytes avoids allocating
/// a map for each long token in bundles and source files.
fn entropy(value: &str) -> f64 {
    let mut counts = [0usize; 256];
    for byte in value.bytes() {
        counts[byte as usize] += 1;
    }
    counts
        .into_iter()
        .filter(|&n| n > 0)
        .map(|count| {
            let p = count as f64 / value.len() as f64;
            -p * p.log2()
        })
        .sum()
}

/// Match quoted values (including escaped quotes and embedded delimiters).
/// An unmatched opening quote falls back to the same boundaries as a bare value.
fn assignment_value(rest: &str) -> (usize, &str, usize) {
    let opening = usize::from(rest.starts_with(['"', '\'', '`']));
    let body = &rest[opening..];
    if opening != 0 {
        let quote = rest.as_bytes()[0] as char;
        let mut chars = body.char_indices();
        while let Some((index, c)) = chars.next() {
            if c == quote {
                return (opening, &body[..index], index + 2);
            }
            if c == '\\' {
                chars.next();
            }
        }
    }
    let end = body
        .find(|c: char| {
            c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()) || "\"'`,;#&)}]<>".contains(c)
        })
        .unwrap_or(body.len());
    (opening, &body[..end], opening + end)
}

fn scan_line(text: &str, line: usize, level: Level, hits: &mut Vec<Finding>) {
    // All secondary matches must use a version without bunker credentials.
    // In particular, entropy previews could otherwise show the query's tail.
    let safe = BUNKER_URL.replace_all(text, |m: &regex::Captures<'_>| {
        bunker_address(&m[0]).to_owned()
    });
    let mut add = |pattern, regex: &Regex, input: &str| {
        hits.extend(
            regex
                .find_iter(input)
                .map(|m| Finding::value(pattern, line, m.as_str())),
        );
    };
    add(Pattern::Nsec, &NSEC, &safe);
    add(Pattern::BunkerSecret, &BUNKER_SECRET, &safe);
    add(Pattern::BunkerUrl, &BUNKER_URL, text);
    if level == Level::Low {
        return;
    }
    add(Pattern::Hex, &HEX, &safe);

    let mut assignments = Vec::new();
    let mut offset = 0;
    while let Some(captures) = ASSIGNMENT.captures_at(&safe, offset) {
        let prefix = captures.get(0).unwrap();
        if prefix.end() == safe.len() {
            break;
        }
        let (opening, value, consumed) = assignment_value(&safe[prefix.end()..]);
        offset = prefix.end() + consumed;
        if level == Level::High {
            assignments.push(prefix.start()..offset);
        }
        let mut preview = safe[prefix.start()..prefix.end() + opening].to_owned();
        preview.push_str(&redact(value, false));
        // Key and value define identity independently of quoting and separators.
        let fingerprint = Sha256::new()
            .chain_update(&captures[1])
            .chain_update([0])
            .chain_update(value)
            .finalize()
            .into();
        hits.push(Finding {
            pattern: Pattern::Assignment,
            line,
            preview,
            fingerprint,
        });
    }
    hits.extend(
        PEM.find_iter(&safe)
            .map(|m| Finding::value(Pattern::Pem, line, m.as_str())),
    );
    if level == Level::High {
        let mut assignments = assignments.iter().peekable();
        for m in ENTROPY.find_iter(&safe) {
            while assignments
                .next_if(|range| range.end <= m.start())
                .is_some()
            {}
            if assignments
                .peek()
                .is_some_and(|range| range.start < m.end())
            {
                continue;
            }
            if entropy(m.as_str()) > 4.5 {
                hits.push(Finding::value(Pattern::Entropy, line, m.as_str()));
            }
        }
    }
}

/// Read one line at a time. Return `None` for a binary file and discard partial
/// results on I/O errors so the report explicitly flags an incomplete scan.
pub(super) fn scan_reader(
    path: &str,
    mut input: impl BufRead,
    level: Level,
) -> io::Result<Option<Vec<Finding>>> {
    let sample = input.fill_buf()?;
    if sample[..sample.len().min(512)].contains(&0) {
        return Ok(None);
    }
    let mut hits = vec![];
    if level != Level::Low {
        let filename = Path::new(path)
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or_default();
        if filename == ".env" || filename.starts_with(".env.") {
            hits.push(Finding::file(Pattern::DotenvFile));
        }
        if KEY_FILE.is_match(filename) {
            hits.push(Finding::file(Pattern::KeyFile));
        }
        if CREDENTIALS_FILE.is_match(filename) {
            hits.push(Finding::file(Pattern::CredentialsFile));
        }
    }
    let mut bytes = Zeroizing::new(Vec::new());
    let mut line = 0;
    while input.read_until(b'\n', &mut bytes)? > 0 {
        line += 1;
        let text = String::from_utf8_lossy(&bytes);
        scan_line(text.trim_end_matches('\n'), line, level, &mut hits);
        bytes.fill(0);
        bytes.clear();
    }
    Ok(Some(hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entropy_threshold_and_short_redactions() {
        assert_eq!(entropy(""), 0.0);
        assert_eq!(entropy("aaaaaaaa"), 0.0);
        assert_eq!(entropy("abab"), 1.0);
        assert!(entropy("aB3$xZ9@kL5#mN7&pQ2!") > 4.0);
        assert!(entropy("abcabcabcabcabcabc") < 2.0);
        for len in 0..=200 {
            let input = "x".repeat(len);
            let visible = redact(&input, true).matches('x').count();
            assert!(visible * 3 <= len);
            if len < 5 {
                assert_eq!(visible, 0);
            }
        }
        assert_eq!(redact("aáä🍏中word", false), "a…");
        assert_eq!(redact(&"q".repeat(32), true), "qqqqq…qq");
        assert_eq!(redact(&"q".repeat(64), true), "qqqqqq…qqqq");
        assert_eq!(redact(&"q".repeat(64), false), "qqqqqq…");
    }

    #[test]
    fn assignment_delimiters_and_escaped_or_unclosed_quotes() {
        for suffix in [
            "\"", "'", "`", ",", ";", "#", "&", ")", "}", "]", "<", ">", " ", "\t",
        ] {
            let input = format!("abc{suffix}rest");
            assert_eq!(assignment_value(&input), (0, "abc", 3));
        }
        for quote in ["\"", "'", "`"] {
            let value = format!("alpha\\{quote}bravo&charlie");
            let input = format!("{quote}{value}{quote},public=1");
            assert_eq!(
                assignment_value(&input),
                (1, value.as_str(), value.len() + 2)
            );
            assert_eq!(assignment_value(&format!("{quote}abc#rest")), (1, "abc", 4));
        }
    }
}
