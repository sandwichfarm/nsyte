//! Inspect a site's file tree, all of an author's sites, or the user's deployment.

use std::{cmp::Reverse, collections::HashMap};

use anyhow::Result;
use rustic_applesauce::helpers::relay_set;
use serde_json::json;

use crate::{
    Args, Config, Event, Exit, config,
    manifest::{NAMED_KIND, ROOT_KIND},
    relay::{self, Seen},
    resolve,
    ui::{self, Logger, bold, cyan, gray, green, magenta, red, white, yellow},
    unique,
};

mod debug;
mod tree;

pub use tree::{ListTreeItem, browse_tree, list_tree};

type Output<'a> = dyn FnMut(String) + Send + 'a;

/// Run `list`, `sites`, or `debug`, displaying progress as each request completes.
pub async fn run(args: &Args) -> Result<()> {
    run_to(args, &mut |line| println!("{line}"))
        .await
        .map_err(|error| {
            if error.is::<Exit>() || args.command == "debug" {
                return error;
            }
            let subject = if args.command == "sites" {
                "sites"
            } else {
                "files"
            };
            let message = format!("Error listing {subject}: {error}");
            Logger::new("error-utils").error(&message);
            anyhow::anyhow!(message)
        })
}

async fn run_to(args: &Args, out: &mut Output<'_>) -> Result<()> {
    if args.command == "debug" {
        return debug::run(args, out).await;
    }

    let config = config::load(args)?;
    let pubkey = resolve::pubkey(args, &config).await?;
    let relays = initial_relays(args, &config)?;
    let all_sites = args.command == "sites";
    if relays.is_empty() {
        let marker = if all_sites { "✗ " } else { "" };
        out(red(format!(
            "{marker}No relays configured and fallbacks disabled."
        )));
        return Err(Exit(1).into());
    }
    if all_sites {
        sites(&pubkey, relays, out).await;
        Ok(())
    } else {
        list(args, &pubkey, &relays, out).await
    }
}

// Neither command permits the general resolver's implicit relay defaults.
// "sites" uses Applesauce relay normalization. "list" keeps config spelling.
pub(crate) fn initial_relays(args: &Args, config: &Config) -> Result<Vec<String>> {
    let mut relays = match args.get("relays") {
        Some(input) => resolve::parse_relays_checked(input)?,
        None => config.relays.clone(),
    };
    if args.flag("use-fallbacks") || args.flag("use-fallback-relays") {
        relays.extend(crate::broadcast_relays());
        relays = unique(relays);
    }
    if args.command != "list" {
        relays = relay_set(relays);
    }
    Ok(relays)
}

pub(crate) fn normalize_filter(filter: Option<&str>) -> Option<String> {
    let filter = filter.filter(|s| !s.is_empty())?;
    let mut path = filter.strip_prefix('/').unwrap_or(filter).to_owned();
    if !path.contains('.') && !path.ends_with('/') {
        path.push('/');
    }
    Some(path)
}

pub(crate) fn matches_filter(path: &str, filter: &str) -> bool {
    let path = path.strip_prefix('/').unwrap_or(path);
    path.strip_prefix(filter).is_some_and(|rest| {
        filter.ends_with('/') || rest.is_empty() || rest.starts_with(['.', '/'])
    })
}

pub(crate) fn site_type(name: Option<&str>) -> String {
    match name.filter(|s| !s.is_empty()) {
        Some(name) => format!("named site \"{}\"", ui::safe_text(name)),
        None => "root site".into(),
    }
}

async fn list(args: &Args, pubkey: &str, relays: &[String], out: &mut Output<'_>) -> Result<()> {
    let filter = normalize_filter(args.pos(0));
    let name = args.get("name").filter(|s| !s.is_empty());
    let site = site_type(name);
    let owner = resolve::display_name(pubkey).await;
    out(cyan(format!(
        "Listing files for {site} owned by {} on relays: {}",
        bold(owner),
        ui::display_urls(relays)
    )));
    if let Some(path) = &filter {
        out(cyan(format!("Filtering by path: {}", ui::safe_text(path))));
    }

    let manifest = relay::manifest(relays, pubkey, name).await;
    show_files(manifest, &site, filter.as_deref(), out)
}

fn show_files(
    result: Result<Option<Seen>>,
    site: &str,
    filter: Option<&str>,
    out: &mut Output<'_>,
) -> Result<()> {
    let Some(found) = result? else {
        out(red(format!("No manifest event found for {site}")));
        return Err(Exit(1).into());
    };
    let manifest = found.event;
    let mut paths = manifest.values("path");
    if let Some(filter) = filter {
        paths.retain(|p| matches_filter(p, filter));
    }

    out(format!("\n{}", bold("Manifest:")));
    out(cyan(ui::manifest_age(&manifest.id, manifest.created_at)));
    let divider = gray("─".repeat(80));
    out(divider.clone());

    if paths.is_empty() {
        out(match filter {
            Some(path) => yellow(format!(
                "No files found matching path: {}",
                ui::safe_text(path)
            )),
            None => yellow("No files found in this manifest."),
        });
        return Ok(());
    }

    out(bold("Files:"));
    for row in list_tree(&paths) {
        let name = row.display_name();
        let prefix = row.prefix();
        let label = if row.is_directory {
            gray(format!("{name}/"))
        } else {
            white(name)
        };
        out(format!("{}{label}", gray(prefix)));
    }
    out(divider);
    out(format!("Total files: {}", paths.len()));
    Ok(())
}

async fn sites(pubkey: &str, relays: Vec<String>, out: &mut Output<'_>) {
    out(cyan(format!(
        "Fetching outbox relays for {}",
        bold(resolve::display_name(pubkey).await)
    )));
    let relays = relay_set(relays.into_iter().chain(resolve::outboxes(pubkey).await));
    let sources = relays
        .iter()
        .map(|url| ui::display_url(url))
        .collect::<Vec<_>>()
        .join(" ");
    out(cyan(format!(
        "Fetching sites for {} from relays: {sources}",
        bold(resolve::display_name(pubkey).await)
    )));

    let filter = json!({"kinds": [ROOT_KIND, NAMED_KIND], "authors": [pubkey]});
    let log = Logger::new("nsite");
    log.debug(format!("Filter: {filter}"));
    log.debug(format!("Relays: {sources}"));
    show_sites(relay::sync(&relays, filter).await, out);
}

/// Select the latest revision per address. Equal timestamps preserve the
/// first-seen event and the root precedes named sites in display-order ties.
pub(crate) fn latest_sites(events: &[Seen]) -> Vec<&Event> {
    let mut positions = HashMap::new();
    let mut root: Option<&Event> = None;
    let mut named: Vec<&Event> = Vec::new();
    for seen in events {
        let event = &seen.event;
        match event.kind {
            ROOT_KIND if root.is_none_or(|old| event.created_at > old.created_at) => {
                root = Some(event);
            }
            NAMED_KIND => {
                let Some(name) = event.tag("d").filter(|name| !name.is_empty()) else {
                    continue;
                };
                let position = *positions.entry(name).or_insert_with(|| {
                    named.push(event);
                    named.len() - 1
                });
                if event.created_at > named[position].created_at {
                    named[position] = event;
                }
            }
            _ => {}
        }
    }
    let mut sites: Vec<_> = root.into_iter().chain(named).collect();
    sites.sort_by_key(|event| Reverse(event.created_at));
    sites
}

fn description(event: &Event) -> String {
    let Some(text) = event.tag("description").filter(|s| !s.is_empty()) else {
        return gray("No description");
    };
    // String.length and substring in the original CLI count UTF-16 code units.
    let units: Vec<_> = text.encode_utf16().take(61).collect();
    if units.len() > 60 {
        format!(
            "{}...",
            ui::safe_text(&String::from_utf16_lossy(&units[..57]))
        )
    } else {
        ui::safe_text(text)
    }
}

fn show_sites(events: Result<Vec<Seen>>, out: &mut Output<'_>) {
    let events = events.unwrap_or_else(|error| {
        out(yellow(format!("Warning: Error fetching events: {error}")));
        Vec::new()
    });
    if events.is_empty() {
        out(yellow("\nNo sites found for this pubkey."));
        return;
    }

    let sites = latest_sites(&events);
    out(green(format!("\nFound {} site(s):", sites.len())));
    let divider = "─".repeat(100);
    out(gray(&divider));
    for event in sites {
        let (label, length) = if event.kind == ROOT_KIND {
            (cyan("ROOT"), 4)
        } else {
            let text = format!(
                "NAMED:{}",
                ui::safe_text(event.tag("d").unwrap_or_default())
            );
            (magenta(&text), text.encode_utf16().count())
        };
        let width = 20.max(length + 1);
        let indent = " ".repeat(width);
        let title = event
            .tag("title")
            .filter(|s| !s.is_empty())
            .map_or_else(|| gray("Untitled"), ui::safe_text);
        let updated = ui::timestamp(event.created_at);
        let count = path_tags(event).count();
        out(format!(
            "\n{label}{}{}",
            " ".repeat(width - length),
            bold(title)
        ));
        out(format!("{indent}{}", description(event)));
        out(format!(
            "{indent}{}",
            gray(format!("Files: {count} | Updated: {updated}"))
        ));
        out(format!(
            "{indent}{}",
            gray(format!("Event ID: {}", event.id))
        ));
    }
    out(gray(format!("\n{divider}")));
}

fn path_tags(event: &Event) -> impl Iterator<Item = &Vec<String>> {
    event
        .tags
        .iter()
        .filter(|tag| tag.first().is_some_and(|key| key == "path"))
}

#[cfg(test)]
mod tests;
