//! Ordered .nsyte-ignore rules. Patterns are anchored to the process working directory.

use std::{borrow::Cow, fs, io::ErrorKind, path::Path};

use fancy_regex::Regex;

use crate::ui::Logger;

pub const DEFAULT_IGNORE_PATTERNS: &[&str] = &[
    ".git/**",
    ".DS_Store",
    "node_modules/**",
    ".nsyte-ignore",
    ".nsite-ignore",
    ".nsite/config.json",
    ".vscode/**",
];

#[derive(Clone, Debug)]
enum Pattern {
    Directory(String),
    Glob(Box<Regex>),
}

#[derive(Clone, Debug)]
struct Rule {
    pattern: Pattern,
    negate: bool,
}

/// Reusable ignore list for deployments and the remote file browser.
#[derive(Clone, Debug)]
pub struct IgnoreRules {
    rules: Vec<Rule>,
    has_file: bool,
    log: Logger,
}

impl IgnoreRules {
    /// Append custom rules to the defaults. An unreadable ignore file is nonfatal.
    pub fn read(dir: &Path) -> Self {
        let log = Logger::new("files");
        let text = match fs::read(dir.join(".nsyte-ignore")) {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                log.debug(format!(
                    "No .nsyte-ignore file found in {}, using default ignore patterns.",
                    dir.display()
                ));
                None
            }
            Err(error) => {
                log.warn(format!(
                    "Failed to read .nsyte-ignore file from {}: {error}. Using default ignore patterns.",
                    dir.display()
                ));
                None
            }
        };
        let custom: Vec<_> = text
            .as_deref()
            .unwrap_or_default()
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if text.is_some() {
            log.info(format!(
                "Found .nsyte-ignore in {}, loaded {} custom rules.",
                dir.display(),
                custom.len()
            ));
        }
        let rules = DEFAULT_IGNORE_PATTERNS
            .iter()
            .copied()
            .chain(custom)
            .filter_map(Rule::parse)
            .collect();
        Self {
            rules,
            has_file: text.is_some(),
            log,
        }
    }

    pub(super) fn has_file(&self) -> bool {
        self.has_file
    }

    /// Check a path relative to the rule file, using the same path for dotfile detection.
    pub fn ignored(&self, path: &str, is_dir: bool) -> bool {
        let mut path = path.replace('\\', "/");
        if is_dir && !path.ends_with('/') {
            path.push('/');
        }
        self.matches(&path, is_dir, &path)
    }

    pub(super) fn matches(&self, path: &str, is_dir: bool, site_path: &str) -> bool {
        let bare = code_units(if is_dir {
            path.trim_end_matches('/')
        } else {
            path
        });
        // Last matching rule wins, even for explicitly included dotfiles.
        for rule in self.rules.iter().rev() {
            let matched = match &rule.pattern {
                Pattern::Directory(prefix) => path.starts_with(prefix),
                // If matching exceeds the backtracking limit, err on the side of exclusion.
                Pattern::Glob(regex) => regex.is_match(&bare).unwrap_or(!rule.negate),
            };
            if matched {
                let status = if rule.negate {
                    "NOT IGNORED"
                } else {
                    "IGNORED"
                };
                self.log.debug(format!(
                    "Ignore check for {path}: {status} (last match rule)"
                ));
                return !rule.negate;
            }
        }

        // A build root such as .sveltekit/output must not implicitly hide its entire site.
        let hidden = site_path
            .split('/')
            .any(|p| p.starts_with('.') && p != ".well-known");
        if hidden {
            self.log.debug(format!(
                "Implicitly ignoring dotfile/dir (no rule matched): {path}"
            ));
        }
        hidden
    }
}

impl Rule {
    fn parse(raw: &str) -> Option<Self> {
        let negate = raw.starts_with('!');
        let pattern = raw.strip_prefix('!').unwrap_or(raw);
        if pattern.is_empty() {
            return None;
        }
        let pattern = if pattern.ends_with('/') {
            // Trailing-slash rules in nsyte are literal directory prefixes.
            Pattern::Directory(pattern.to_owned())
        } else {
            #[cfg(windows)]
            let pattern = &windows_glob(pattern);
            match Regex::new(&glob(&code_units(pattern))) {
                Ok(regex) => Pattern::Glob(Box::new(regex)),
                Err(error) => {
                    Logger::new("files").warn(format!(
                        "Invalid pattern in .nsyte-ignore, skipping: \"{raw}\" - Error: {error}"
                    ));
                    return None;
                }
            }
        };
        Some(Self { pattern, negate })
    }
}

/// Deno's non-Unicode regular expressions consume one UTF-16 code unit per ? or class.
/// Encode surrogate units above the BMP so each becomes one distinct Rust scalar.
fn code_units(value: &str) -> Cow<'_, str> {
    if value.is_ascii() {
        return Cow::Borrowed(value);
    }
    value
        .encode_utf16()
        .map(|unit| {
            let n = u32::from(unit);
            char::from_u32(n).unwrap_or_else(|| char::from_u32(0x10000 + n).unwrap())
        })
        .collect()
}

/// Translate the @std/path glob dialect. Only a complete ** component crosses folders.
fn glob(pattern: &str) -> String {
    let mut regex = String::from("^");
    if pattern.starts_with('/') {
        regex.push_str("/+");
    }
    let mut rest = pattern.trim_start_matches('/');
    while !rest.is_empty() {
        if rest == "**" {
            regex.push_str("(?s:.*)");
            break;
        }
        if let Some(tail) = rest.strip_prefix("**/") {
            regex.push_str("(?:[^/]+/+)*");
            rest = tail.trim_start_matches('/');
        } else {
            let (expression, tail) = segment(rest);
            regex.push_str(&expression);
            rest = tail.trim_start_matches('/');
            if !rest.is_empty() {
                regex.push_str("/+");
            }
        }
    }
    regex.push_str("/*$");
    regex
}

/// Compile up to the next separator outside of an alternative group.
fn segment(part: &str) -> (String, &str) {
    let literal_segment = || {
        let (raw, tail) = part.split_once('/').unwrap_or((part, ""));
        (regex::escape(raw), tail)
    };
    let mut regex = String::new();
    let mut groups = Vec::new();
    let mut chars = part.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '/' if groups.is_empty() => break,
            '\\' => {
                let Some(literal) = chars.next() else {
                    return literal_segment();
                };
                regex.push_str(&regex::escape(&literal.to_string()));
            }
            '[' => {
                regex.push('[');
                if chars.as_str().starts_with('!') {
                    chars.next();
                    regex.push('^');
                } else if chars.as_str().starts_with('^') {
                    chars.next();
                    regex.push_str(r"\^");
                }
                loop {
                    let Some(c) = chars.next() else {
                        return literal_segment();
                    };
                    match c {
                        ']' => {
                            regex.push(']');
                            break;
                        }
                        '\\' => {
                            let Some(literal) = chars.next() else {
                                return literal_segment();
                            };
                            regex.push_str(&regex::escape(&literal.to_string()));
                        }
                        '[' if chars.as_str().starts_with(':') => {
                            // Regex supports POSIX character classes such as [[:digit:]].
                            regex.push('[');
                            regex.extend(chars.by_ref().take_while(|c| *c != ']'));
                            regex.push(']');
                        }
                        '[' => regex.push_str(r"\["),
                        _ => regex.push(c),
                    }
                }
            }
            '{' => {
                groups.push('{');
                regex.push_str("(?:");
            }
            '}' if groups.last() == Some(&'{') => {
                groups.pop();
                regex.push(')');
            }
            ',' if groups.last() == Some(&'{') => regex.push('|'),
            '@' | '+' | '*' | '?' | '!' if chars.as_str().starts_with('(') => {
                chars.next();
                groups.push(ch);
                regex.push_str(if ch == '!' { "(?!" } else { "(?:" });
            }
            '|' if !groups.is_empty() && groups.last() != Some(&'{') => regex.push('|'),
            ')' if !groups.is_empty() && groups.last() != Some(&'{') => {
                regex.push(')');
                match groups.pop().unwrap() {
                    '@' => {}
                    '!' => regex.push_str("[^/]*"),
                    suffix => regex.push(suffix),
                }
            }
            '*' => {
                chars = chars.as_str().trim_start_matches('*').chars();
                regex.push_str("[^/]*");
            }
            '?' => regex.push('.'),
            _ => regex.push_str(&regex::escape(&ch.to_string())),
        }
    }
    if groups.is_empty() {
        (regex, chars.as_str())
    } else {
        literal_segment()
    }
}

/// Windows @std/path accepts either separator and uses backticks for escapes.
#[cfg(any(windows, test))]
pub(super) fn windows_glob(pattern: &str) -> String {
    let mut result = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => result.push('/'),
            '`' => {
                if let Some(literal) = chars.next() {
                    result.push('\\');
                    result.push(literal);
                } else {
                    result.push(c);
                }
            }
            _ => result.push(c),
        }
    }
    result
}
