use std::collections::{HashMap, HashSet};

use super::{CheckedFile, Servers};
use crate::{Event, files::path_order, relay::Seen, ui};

/// Count distinct versions per relay, including relays that only have older events.
pub(super) fn relay_summary(history: &[Seen]) -> Vec<(&str, usize)> {
    let mut ids = HashMap::<&str, HashSet<&str>>::new();
    for seen in history {
        for relay in &seen.relays {
            ids.entry(relay).or_default().insert(&seen.event.id);
        }
    }
    let mut counts: Vec<_> = ids
        .into_iter()
        .map(|(relay, versions)| (relay, versions.len()))
        .collect();
    counts.sort_by(|(a, ac), (b, bc)| bc.cmp(ac).then_with(|| path_order(a, b)));
    counts
}

fn server_legend(lines: &mut Vec<String>, servers: &Servers) {
    if servers.all.is_empty() {
        return;
    }
    lines.push(ui::bold("\nManifest Hint Servers:"));
    if servers.hints().is_empty() {
        lines.push(ui::gray("  None listed on the current manifest."));
    }
    for (index, server) in servers.all.iter().enumerate() {
        if index == servers.hint_count {
            lines.push(ui::bold("\nAdditional User Blossom Servers:"));
        }
        let symbol = ui::server_color(index, ui::server_symbol(index));
        lines.push(format!("  {symbol} {}", ui::display_url(server)));
    }
}

fn versions(lines: &mut Vec<String>, history: &[Seen], relays: &[(&str, usize)]) {
    let colors: HashMap<_, _> = relays
        .iter()
        .enumerate()
        .map(|(i, &(relay, _))| (relay, i))
        .collect();
    lines.push(format!("\n{}", ui::bold("Manifest Versions:")));
    for (index, seen) in history.iter().enumerate() {
        let label = if index == 0 {
            ui::green("latest")
        } else {
            ui::yellow(format!("older #{index}"))
        };
        let event = &seen.event;
        let age = ui::manifest_age(&event.id, event.created_at);
        let file_count = event
            .tags
            .iter()
            .filter(|tag| tag.first().is_some_and(|key| key == "path"))
            .count();
        lines.push(format!("  {label} {age} ({file_count} files)"));
        if !seen.relays.is_empty() {
            let mut sources: Vec<_> = seen.relays.iter().map(String::as_str).collect();
            sources.sort_unstable();
            let list = sources
                .into_iter()
                .map(|url| ui::relay_color(colors[url], ui::display_url(url)))
                .collect::<Vec<_>>()
                .join(&ui::gray(", "));
            lines.push(format!("{}{list}", ui::gray("    seen on: ")));
        }
    }
}

fn tree(lines: &mut Vec<String>, files: &[CheckedFile]) {
    lines.push(ui::bold("Files:"));
    lines.push(ui::gray("─".repeat(100)));
    let width = files
        .iter()
        .map(|file| file.available.len())
        .max()
        .unwrap_or_default()
        .max(1);
    let paths = files
        .iter()
        .map(|file| file.entry.path.clone())
        .collect::<Vec<_>>();
    for item in ui::list_tree(&paths) {
        let name = item.display_name();
        let prefix = ui::gray(item.prefix());
        if item.is_directory {
            lines.push(format!(
                "{} {prefix}{}",
                " ".repeat(width),
                ui::gray(format!("{name}/"))
            ));
        } else {
            let file = &files[item.index.expect("a tree leaf has a file index")];
            let mut symbols = String::new();
            for &server in &file.available {
                symbols.push_str(&ui::server_color(server, ui::server_symbol(server)));
            }
            symbols.push_str(&" ".repeat(width - file.available.len()));
            let hash = ui::gray(format!(
                " [{}]",
                ui::safe_text(&ui::truncate_hash(&file.entry.sha256))
            ));
            lines.push(format!("{symbols} {prefix}{}{hash}", ui::white(name)));
        }
    }
}

fn bars(lines: &mut Vec<String>, servers: &Servers, counts: &[usize], total: usize) {
    let progress = servers
        .all
        .iter()
        .zip(counts)
        .map(|(url, &completed)| {
            (
                url.clone(),
                ui::ServerProgress {
                    total,
                    completed,
                    failed: total - completed,
                    ..Default::default()
                },
            )
        })
        .collect();
    if !servers.hints().is_empty() {
        lines.push(ui::bold("Files on Manifest Hint Servers:"));
        lines.push(ui::server_progress_bars(servers.hints(), &progress, None));
    } else if !servers.all.is_empty() {
        lines.push(ui::yellow(
            "No server hints listed on the current manifest.",
        ));
    }
    if !servers.additional().is_empty() {
        lines.push(ui::bold("\nFiles on Additional User Servers:"));
        lines.push(ui::server_progress_bars(
            servers.additional(),
            &progress,
            None,
        ));
    }
    lines.push(ui::gray("Use --full to show the full file list."));
}

pub(super) fn render(
    current: &Event,
    history: &[Seen],
    servers: &Servers,
    files: &[CheckedFile],
    filter: Option<&str>,
    full: bool,
) -> String {
    let relays = relay_summary(history);
    let mut lines = vec![
        format!("\n{}", ui::bold("Current Manifest:")),
        ui::cyan(ui::manifest_age(&current.id, current.created_at)),
        ui::gray("─".repeat(80)),
    ];
    if !relays.is_empty() {
        lines.push(ui::bold("Manifest Relay Coverage:"));
        for (i, (relay, count)) in relays.iter().enumerate() {
            let symbol = if i % 2 == 0 {
                ui::RELAY_SYMBOL
            } else {
                ui::RELAY_SYMBOL_ALT
            };
            let label = if *count == 1 { "version" } else { "versions" };
            lines.push(format!(
                "  {} {} ({count} {label})",
                ui::relay_color(i, symbol),
                ui::display_url(relay)
            ));
        }
    }
    server_legend(&mut lines, servers);
    versions(&mut lines, history, &relays);
    lines.push(ui::gray("─".repeat(100)));

    let mut counts = vec![0; servers.all.len()];
    for file in files {
        for &index in &file.available {
            counts[index] += 1;
        }
    }
    if files.is_empty() {
        let message = match filter {
            Some(path) => format!("No files found matching path: {}", ui::safe_text(path)),
            None => "No files found in this manifest.".to_owned(),
        };
        lines.push(ui::yellow(message));
    } else {
        if full {
            tree(&mut lines, files);
        } else {
            bars(&mut lines, servers, &counts, files.len());
        }
        lines.push(ui::gray("─".repeat(100)));
    }

    let available = counts.iter().filter(|&&count| count > 0).count();
    lines.extend([
        format!("\n{}", ui::bold("Summary:")),
        format!("Total files: {}", files.len()),
        format!("Manifest versions found on {} relay(s)", relays.len()),
        format!("Manifest hint servers: {}", servers.hint_count),
        format!("Additional user servers: {}", servers.additional().len()),
        format!("Files available on {available} checked server(s)"),
        format!("Manifest versions found: {}", history.len()),
    ]);
    lines.join("\n")
}
