//! Group and print findings for both the standalone scan and the deploy check.

use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::Path,
    time::Instant,
};

use anyhow::Result;
use icu_collator::{Collator, CollatorPreferences, preferences::CollationNumericOrdering};
use sha2::{Digest, Sha256};

use super::{
    Level,
    detect::{Finding, Pattern},
};
use crate::ui;

const MAX_VISIBLE_GROUPS: usize = 10;
const MAX_VERBOSE_LOCATIONS: usize = 20;

type ScannedFile = (String, io::Result<Option<Vec<Finding>>>);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Value,
    File,
    Unreadable,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Severity {
    High,
    Medium,
    Low,
}

impl Pattern {
    fn kind(self) -> Kind {
        match self {
            Self::DotenvFile | Self::KeyFile | Self::CredentialsFile => Kind::File,
            Self::Unreadable => Kind::Unreadable,
            _ => Kind::Value,
        }
    }

    fn severity(self) -> Severity {
        match self {
            Self::Nsec | Self::BunkerSecret | Self::BunkerUrl | Self::Pem => Severity::High,
            Self::Entropy | Self::Unreadable => Severity::Low,
            _ => Severity::Medium,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Nsec => "Nostr private key",
            Self::BunkerSecret => "Bunker secret",
            Self::BunkerUrl => "Bunker URL",
            Self::Hex => "64-char hex",
            Self::Assignment => "Secret assignment",
            Self::Pem => "PEM private key",
            Self::Entropy => "Random-looking string",
            Self::DotenvFile => ".env file",
            Self::KeyFile => "Key / certificate file",
            Self::CredentialsFile => "Credentials file",
            Self::Unreadable => "Unreadable file",
        }
    }
}

struct Group {
    pattern: Pattern,
    value: String,
    locations: Vec<String>,
    files: usize,
}

pub(super) struct Report {
    groups: Vec<Group>,
    pub scanned: usize,
    pub skipped: usize,
    flagged_files: usize,
    level: Level,
    duration_ms: u128,
}

#[derive(Clone, Copy)]
pub(super) struct View {
    pub width: usize,
    pub verbose: bool,
    pub quiet: bool,
    pub deploy: bool,
}

impl Report {
    /// Consume files in scan order. Keep only the redacted value, unique
    /// locations and counts once the group identity is established.
    pub fn from_files(level: Level, files: &mut dyn Iterator<Item = ScannedFile>) -> Self {
        let start = Instant::now();
        let mut scanned = 0;
        let mut skipped = 0;
        let mut flagged_files = 0;
        let mut groups = Vec::<Group>::new();
        let mut index = HashMap::new();
        for (path, result) in files {
            let findings = match result {
                Ok(Some(hits)) => {
                    scanned += 1;
                    hits
                }
                Ok(None) => {
                    skipped += 1;
                    continue;
                }
                Err(_) => {
                    skipped += 1;
                    vec![Finding::file(Pattern::Unreadable)]
                }
            };
            if findings.is_empty() {
                continue;
            }
            if findings.iter().any(|f| f.pattern.kind() == Kind::File) {
                flagged_files += 1;
            }
            let display_path = super::detect::display_path(&path);
            let mut in_file = HashSet::new();
            for finding in findings {
                let pattern = finding.pattern;
                let location = if finding.line == 0 {
                    display_path.clone()
                } else {
                    format!("{display_path}:{}", finding.line)
                };
                // A PEM header identifies no particular key. Group it only
                // with identical headers found at this same location.
                let identity = if pattern == Pattern::Pem {
                    Sha256::digest(format!("{path}:{}", finding.line)).into()
                } else {
                    finding.fingerprint
                };
                let group_id = *index.entry((pattern, identity)).or_insert_with(|| {
                    groups.push(Group {
                        pattern,
                        value: ui::safe_text(&finding.preview),
                        locations: vec![],
                        files: 0,
                    });
                    groups.len() - 1
                });
                let group = &mut groups[group_id];
                if in_file.insert(group_id) {
                    group.files += 1;
                } else if group.locations.last() == Some(&location) {
                    continue;
                }
                group.locations.push(location);
            }
        }
        let duration_ms = start.elapsed().as_millis();
        let mut prefs = CollatorPreferences::default();
        prefs.numeric_ordering = Some(CollationNumericOrdering::True);
        let collator =
            Collator::try_new(prefs, Default::default()).expect("compiled collation data");
        for group in &mut groups {
            match group.pattern.kind() {
                Kind::File => group.value = describe_files(&group.locations),
                Kind::Unreadable => group.value = "could not be read".into(),
                Kind::Value => {}
            }
            group.locations.sort_by(|a, b| collator.compare(a, b));
        }
        groups.sort_by_key(|group| (group.pattern.kind(), group.pattern.severity(), group.files));
        Self {
            groups,
            scanned,
            skipped,
            flagged_files,
            level,
            duration_ms,
        }
    }

    pub fn count(&self) -> usize {
        self.groups.len()
    }

    pub fn likely(&self) -> usize {
        self.groups
            .iter()
            .filter(|g| g.pattern.severity() == Severity::High)
            .count()
    }

    fn summary(&self) -> String {
        let skipped = if self.skipped == 0 {
            String::new()
        } else {
            format!(" ({} binary skipped)", self.skipped)
        };
        let headline = if self.count() == 0 {
            ui::green("No secrets found")
        } else {
            ui::bold(format!("{} to review", plural(self.count(), "thing")))
        };
        let stats = ui::dim(format!(
            " · {} scanned{skipped} · {} level · {}ms",
            plural(self.scanned, "file"),
            self.level.name(),
            self.duration_ms
        ));
        format!("  {headline}{stats}")
    }

    fn verdict(&self, out: &mut dyn Write, deploy: bool) -> io::Result<()> {
        let likely = self.likely();
        let maybe = self
            .groups
            .iter()
            .filter(|g| g.pattern.kind() == Kind::Value)
            .count()
            - likely;
        let flagged = self.flagged_files;
        let unreadable: usize = self
            .groups
            .iter()
            .filter(|g| g.pattern.kind() == Kind::Unreadable)
            .map(|g| g.files)
            .sum();

        if likely > 0 {
            let alert = if likely == 1 {
                "1 looks like a real secret".into()
            } else {
                format!("{likely} look like real secrets")
            };
            let what = if likely == 1 { "it" } else { "them" };
            let advice = if deploy {
                "or add the files to .nsyte-ignore."
            } else {
                "before deploying."
            };
            writeln!(out, "  {} — remove {what} {advice}", ui::red(alert))?;
        }
        if maybe > 0 {
            let hint = if self.groups.iter().any(|g| g.pattern == Pattern::Hex) {
                "64-char hex is usually a hash, pubkey or event id."
            } else if self.groups.iter().any(|g| g.pattern == Pattern::Entropy) {
                "long random-looking strings are often bundled hashes or ids."
            } else {
                "check whether they are real credentials."
            };
            let alert = if maybe == 1 {
                "1 may be a secret".into()
            } else {
                format!("{maybe} may be secrets")
            };
            writeln!(out, "  {} — {hint}", ui::yellow(alert))?;
        }
        if flagged > 0 {
            let alert = if flagged == 1 {
                "1 file has a sensitive name".into()
            } else {
                format!("{flagged} files have sensitive names")
            };
            let what = if flagged == 1 { "it is" } else { "they are" };
            writeln!(
                out,
                "  {} — check {what} meant to be public.",
                ui::dim(alert)
            )?;
        }
        if unreadable > 0 {
            let alert = ui::dim(format!("{} could not be read", plural(unreadable, "file")));
            let what = if unreadable == 1 { "it" } else { "them" };
            writeln!(out, "  {alert} — the scan is incomplete for {what}.")?;
        }
        Ok(())
    }

    /// The caller handles terminal input. In CI the expansion callback always
    /// returns false, leaving a nonblocking hint in place of the extra rows.
    pub fn write(
        &self,
        out: &mut dyn Write,
        view: View,
        expand: fn(&mut dyn Write, usize) -> Result<bool>,
    ) -> Result<()> {
        writeln!(out, "\n{}", self.summary())?;
        if self.groups.is_empty() {
            writeln!(out)?;
            return Ok(());
        }
        if !view.quiet {
            writeln!(out)?;
            let columns = Columns::fit(&self.groups, view.width);
            let values = self
                .groups
                .iter()
                .take_while(|g| g.pattern.kind() == Kind::Value)
                .count();
            let cap = self.likely().max(MAX_VISIBLE_GROUPS);
            let visible = if view.verbose || values <= cap + 1 {
                values
            } else {
                cap
            };
            for group in self.groups[..visible].iter().chain(&self.groups[values..]) {
                writeln!(out, "{}", columns.row(group))?;
                if view.verbose && group.locations.len() > 1 {
                    for location in group.locations.iter().take(MAX_VERBOSE_LOCATIONS) {
                        let path = truncate(location, view.width.saturating_sub(10), true);
                        writeln!(out, "{}", ui::dim(format!("          {path}")))?;
                    }
                    if group.locations.len() > MAX_VERBOSE_LOCATIONS {
                        let extra = group.locations.len() - MAX_VERBOSE_LOCATIONS;
                        writeln!(out, "{}", ui::dim(format!("          … {extra} more")))?;
                    }
                }
            }
            let hidden = &self.groups[visible..values];
            if !hidden.is_empty() {
                if expand(out, hidden.len())? {
                    for group in hidden {
                        writeln!(out, "{}", columns.row(group))?;
                    }
                } else {
                    writeln!(
                        out,
                        "{}",
                        ui::dim(format!(
                            "  … {} more — run with -v to list everything",
                            hidden.len()
                        ))
                    )?;
                }
            }
        }
        writeln!(out)?;
        self.verdict(out, view.deploy)?;
        writeln!(out)?;
        Ok(())
    }
}

fn plural(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn describe_files(paths: &[String]) -> String {
    let names = crate::unique(paths.iter().map(|path| {
        path.rsplit(std::path::is_separator)
            .next()
            .unwrap_or_default()
            .to_owned()
    }));
    let extensions = crate::unique(names.iter().filter_map(|name| {
        let ext = Path::new(name).extension()?.to_string_lossy();
        Some(format!("*.{ext}"))
    }));
    if !extensions.is_empty() && extensions.len() < names.len() {
        extensions.join(", ")
    } else {
        names.join(", ")
    }
}

fn truncate(text: &str, width: usize, keep_end: bool) -> String {
    let len = text.encode_utf16().count();
    if len <= width {
        return text.into();
    }
    if width == 0 {
        return String::new();
    }
    if keep_end {
        format!("…{}", super::utf16_slice(text, len - width + 1, width - 1))
    } else {
        format!("{}…", super::utf16_slice(text, 0, width - 1))
    }
}

fn format_where(locations: &[String], width: usize) -> String {
    if locations.len() == 2 {
        let both = locations.join(", ");
        if both.encode_utf16().count() <= width {
            return both;
        }
    }
    let rest = locations.len() - 1;
    let suffix = if rest == 0 {
        String::new()
    } else {
        format!(" +{rest} more")
    };
    let first = truncate(
        &locations[0],
        width.saturating_sub(suffix.len()).max(1),
        true,
    );
    format!("{first}{suffix}")
}

struct Columns {
    label: usize,
    value: usize,
    count: usize,
    location: usize,
}

impl Columns {
    fn fit(groups: &[Group], width: usize) -> Self {
        let mut label = groups
            .iter()
            .map(|g| g.pattern.label().len())
            .max()
            .unwrap_or_default()
            .min(22);
        let mut value = groups
            .iter()
            .map(|g| g.value.encode_utf16().count())
            .max()
            .unwrap_or_default()
            .min(24);
        let mut count = groups
            .iter()
            .map(|g| plural(g.files, "file").len())
            .max()
            .unwrap_or_default();
        // Keep 26 columns available for paths when possible. Drop the
        // redundant file count first, then shrink values and labels.
        let min = 12 + 26;
        if width < min + label + value + count + 2 {
            count = 0;
        }
        while width < min + label + value && value > 14 {
            value -= 1;
        }
        while width < min + label + value && label > 12 {
            label -= 1;
        }
        let fixed = 12 + label + value + if count > 0 { count + 2 } else { 0 };
        Self {
            label,
            value,
            count,
            location: width.saturating_sub(fixed).max(1),
        }
    }

    fn row(&self, group: &Group) -> String {
        let Self {
            label,
            value,
            count,
            location,
        } = *self;
        let name = format!("{:<label$}", truncate(group.pattern.label(), label, false));
        let (tag, name) = match (group.pattern.kind(), group.pattern.severity()) {
            (Kind::Value, Severity::High) => (ui::red("HIGH"), ui::red(name)),
            (Kind::Value, Severity::Medium) => (ui::yellow("MED "), ui::yellow(name)),
            (Kind::Value, Severity::Low) => (ui::dim("LOW "), ui::dim(name)),
            _ => (ui::dim("FILE"), name),
        };
        let preview = truncate(&group.value, value, false);
        let padding = " ".repeat(value.saturating_sub(preview.encode_utf16().count()));
        let files = if count > 0 {
            format!(
                "{}  ",
                ui::dim(format!("{:<count$}", plural(group.files, "file")))
            )
        } else {
            String::new()
        };
        let path = format_where(&group.locations, location);
        format!("  {tag}  {name}  {preview}{padding}  {files}{path}")
    }
}
