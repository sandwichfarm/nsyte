//! Unsigned event previews shared by the publishing commands.

mod inspector;

use crate::{Args, Template, ui};
use anyhow::{Context, Result};
use chrono::Utc;
use serde::Serialize;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Parse an integer prefix as JavaScript's parseInt does. App handler k tags
/// can contain signed or large numbers, while event filters only match u16.
pub(crate) fn parse_int(input: &str) -> Option<f64> {
    let input =
        input.trim_start_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    let negative = input.starts_with('-');
    let body = input.strip_prefix(['+', '-']).unwrap_or(input);
    let value = if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        let digits = &hex[..hex
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(hex.len())];
        if digits.is_empty() {
            return None;
        }
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() {
            0.0
        } else {
            // Keep at least 61 significant bits for long hex inputs. An extra
            // nonzero digit breaks an exact tie when rounding to binary64.
            let (head, rest) = digits.split_at(digits.len().min(16));
            let mut value = u64::from_str_radix(head, 16).ok()?;
            if rest.bytes().any(|b| b != b'0') {
                value |= 1;
            }
            value as f64 * 16_f64.powi(rest.len().min(256) as i32)
        }
    } else {
        let end = body
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(body.len());
        body[..end].parse::<f64>().ok()?
    };
    Some(if negative { -value } else { value })
}

/// Parse comma-separated filters that can match a Nostr event kind.
pub fn parse_kinds(input: &str) -> Vec<u16> {
    input
        .split(',')
        .filter_map(parse_int)
        .filter(|kind| (0.0..=f64::from(u16::MAX)).contains(kind))
        .map(|kind| kind as u16)
        .collect()
}

/// Borrow the same templates that would be passed to the signer, without
/// acquiring credentials or copying potentially large manifest tag arrays.
struct Preview<'a> {
    template: &'a Template,
    label: String,
    filename: String,
    pubkey: Option<&'a str>,
}

impl<'a> Preview<'a> {
    fn new(args: &Args, template: &'a Template, pubkey: Option<&'a str>) -> Self {
        let kind = template.kind;
        let (label, stem) = match args.command.as_str() {
            "put" => ("Updated Site Manifest".to_owned(), "put-manifest"),
            "snapshot" => ("Snapshot".to_owned(), "snapshot"),
            "delete" | "undeploy" => {
                let site = match args.get("name").filter(|s| !s.is_empty()) {
                    Some(name) => format!("named site \"{}\"", ui::safe_text(name)),
                    None => "root site".to_owned(),
                };
                if args.command == "undeploy" {
                    (format!("Delete {site} Manifest"), "undeploy-delete")
                } else {
                    (format!("Delete {site}"), "delete")
                }
            }
            _ => {
                let (title, stem) = match kind {
                    15128 | 35128 => ("Site Manifest", "manifest"),
                    31990 => ("App Handler", "app-handler"),
                    0 => ("Profile", "profile"),
                    10002 => ("Relay List", "relay-list"),
                    10063 => ("Server List", "server-list"),
                    _ => ("Event", "event"),
                };
                (title.to_owned(), stem)
            }
        };
        Self {
            template,
            label: format!("{label} (kind {kind})"),
            filename: format!("{stem}-{kind}.json"),
            pubkey: if args.command == "put" { pubkey } else { None },
        }
    }

    fn json(&self) -> Result<String> {
        // Only put includes the source manifest's public key in its draft.
        #[derive(Serialize)]
        struct UpdatedManifest<'a> {
            kind: u16,
            pubkey: &'a str,
            created_at: u64,
            content: &'a str,
            tags: &'a [Vec<String>],
        }
        let template = self.template;
        Ok(match self.pubkey {
            Some(pubkey) => serde_json::to_string_pretty(&UpdatedManifest {
                kind: template.kind,
                pubkey,
                created_at: template.created_at,
                content: &template.content,
                tags: &template.tags,
            })?,
            None => serde_json::to_string_pretty(template)?,
        })
    }

    fn write_to(&self, dir: &Path) -> Result<()> {
        // The minute-based directory may already exist. Replace each file
        // atomically so pre-existing preview symlinks are never followed.
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(file, "{}", self.json()?)?;
        file.persist(dir.join(&self.filename))?;
        Ok(())
    }
}

fn temp_parent(paths: [Option<std::ffi::OsString>; 3]) -> PathBuf {
    paths
        .into_iter()
        .flatten()
        .find(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

fn default_output_dir() -> PathBuf {
    let tmp = temp_parent(["TMPDIR", "TEMP", "TMP"].map(std::env::var_os));
    tmp.join(Utc::now().format("nsyte-dry-run-%Y-%m-%d-%H%M").to_string())
}

fn output(
    out: &mut dyn Write,
    args: &Args,
    events: &[Preview<'_>],
    total: Option<usize>,
) -> Result<()> {
    writeln!(out)?;
    for line in [
        "  ┌─────────────────────────────────────────────┐",
        "  │  [DRY RUN] No changes will be made          │",
        "  └─────────────────────────────────────────────┘",
    ] {
        writeln!(out, "{}", ui::yellow(ui::bold(line)))?;
    }
    writeln!(out)?;

    if let Some(total) = total {
        writeln!(out, "{}", ui::bold("  File Summary:"))?;
        writeln!(
            out,
            "{}",
            ui::cyan(format!("    Total local files: {total}"))
        )?;
        if args.command == "put" {
            writeln!(out, "{}", ui::cyan("    Files to transfer: 1"))?;
        }
        writeln!(out)?;
    }
    writeln!(out, "{}", ui::bold("  Events that would be published:"))?;
    for event in events {
        writeln!(out, "{}", ui::cyan(format!("    • {}", event.label)))?;
    }
    writeln!(out)?;

    let dir = args
        .get("dry-run-output")
        .filter(|value| !value.is_empty())
        .map_or_else(default_output_dir, PathBuf::from);
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create preview directory {}", dir.display()))?;
    for event in events {
        event.write_to(&dir).with_context(|| {
            format!(
                "Failed to write preview {}",
                dir.join(&event.filename).display()
            )
        })?;
    }

    writeln!(out, "{}", ui::bold("  Event previews written to:"))?;
    writeln!(
        out,
        "{}",
        ui::dim(format!("    {}/", ui::safe_text(&dir.to_string_lossy())))
    )?;
    for event in events {
        writeln!(out, "{}", ui::dim(format!("      {}", event.filename)))?;
    }
    writeln!(out)?;
    let kinds = parse_kinds(args.get("dry-run-show-kinds").unwrap_or_default());
    for event in events.iter().filter(|e| kinds.contains(&e.template.kind)) {
        writeln!(
            out,
            "\n{}\n",
            ui::cyan(ui::bold(format!("── {} ──", event.label)))
        )?;
        writeln!(out, "{}", ui::highlight_json(&event.json()?))?;
    }
    out.flush()?;
    Ok(())
}

fn show_previews(
    args: &Args,
    templates: &[Template],
    pubkey: Option<&str>,
    total: Option<usize>,
) -> Result<()> {
    let events: Vec<_> = templates
        .iter()
        .map(|t| Preview::new(args, t, pubkey))
        .collect();
    output(&mut io::stdout().lock(), args, &events, total)?;
    if args.command == "deploy"
        && !args.flag("non-interactive")
        && !events.is_empty()
        && io::stdin().is_terminal()
    {
        // A terminal becoming unavailable after writing the previews is not a
        // failed dry run. The guard restores the cursor and input mode on error.
        let _ = inspector::open(&events);
    }
    Ok(())
}

/// Write previews and print a summary. For put, pass the existing manifest's
/// pubkey to preserve the shape of the updated event.
pub fn show(args: &Args, templates: &[Template], pubkey: Option<&str>) -> Result<()> {
    show_previews(
        args,
        templates,
        pubkey,
        (args.command == "put").then_some(1),
    )
}

/// Preview a deployment using the actual local file count, excluding any
/// synthesized /404.html mapping.
pub fn show_with_files(
    args: &Args,
    templates: &[Template],
    pubkey: Option<&str>,
    total: usize,
) -> Result<()> {
    show_previews(args, templates, pubkey, Some(total))
}

#[cfg(test)]
mod tests;
