//! NIP-5A site manifests and immutable snapshots.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use rustic_applesauce::common::helpers::{
    compute_nsite_aggregate_hash, get_blossom_servers_from_list,
};

use crate::{Config, Event, FileEntry, Template};

mod command;
mod identifier;
#[cfg(test)]
mod tests;

pub use command::run;
pub use identifier::{decode_pubkey_base36, encode_pubkey_base36, naddr, suggest_id, validate_id};

pub const ROOT_KIND: u16 = 15128;
pub const NAMED_KIND: u16 = 35128;
pub const SNAPSHOT_KIND: u16 = 5128;

/// Read Blossom server roots in manifest order, skipping invalid server tags.
pub fn servers(event: &Event) -> Vec<String> {
    get_blossom_servers_from_list(&event.tags)
        .into_iter()
        .map(String::from)
        .collect()
}

fn absolute_path(path: &str) -> String {
    if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    }
}

/// Find the configured fallback by its exact scanned path.
pub fn fallback_file<'a>(files: &'a [FileEntry], fallback: Option<&str>) -> Option<&'a FileEntry> {
    let path = absolute_path(fallback.filter(|s| !s.is_empty())?);
    files.iter().find(|file| file.path == path)
}

fn normalized_path(path: &str) -> String {
    if path.starts_with('/') {
        format!("/{}", path.trim_start_matches('/').to_lowercase())
    } else {
        path.to_lowercase()
    }
}

/// Merge successful uploads with scanned files, then create the /404.html alias.
/// Uploads replace exact duplicates in place. Scanned paths are compared after
/// collapsing leading slashes and ignoring case, without changing the emitted path.
pub fn mappings(
    files: &[FileEntry],
    uploaded: &[FileEntry],
    fallback: Option<&str>,
) -> Vec<FileEntry> {
    let mut result = Vec::new();
    let mut positions = HashMap::new();
    let mut seen = HashSet::new();
    for file in uploaded {
        seen.insert(normalized_path(&file.path));
        if let Some(&index) = positions.get(&file.path) {
            result[index] = file.clone();
        } else {
            positions.insert(&file.path, result.len());
            result.push(file.clone());
        }
    }
    for file in files {
        if seen.insert(normalized_path(&file.path)) {
            result.push(file.clone());
        }
    }
    if let Some(local) = fallback_file(files, fallback) {
        let path = normalized_path(&local.path);
        let file = uploaded
            .iter()
            .find(|f| normalized_path(&f.path) == path)
            .unwrap_or(local);
        if !file.sha256.is_empty() {
            let alias = FileEntry {
                path: "/404.html".into(),
                ..file.clone()
            };
            if let Some(current) = result.iter_mut().find(|f| f.path == alias.path) {
                *current = alias;
            } else {
                result.push(alias);
            }
        }
    }
    result
}

/// Build an unsigned root or named site event, retaining file and metadata order.
pub fn site(files: &[FileEntry], config: &Config, created_at: u64) -> Template {
    let mut tags = Vec::new();
    let kind = if let Some(id) = config.id.as_ref().filter(|id| !id.is_empty()) {
        tags.push(vec!["d".into(), id.clone()]);
        NAMED_KIND
    } else {
        ROOT_KIND
    };
    for file in files {
        tags.push(vec![
            "path".into(),
            absolute_path(&file.path),
            file.sha256.clone(),
        ]);
    }
    for (name, values) in [("server", &config.servers), ("relay", &config.relays)] {
        for value in values {
            tags.push(vec![name.into(), value.clone()]);
        }
    }
    for (name, value) in [
        ("title", &config.title),
        ("description", &config.description),
        ("source", &config.source),
    ] {
        if let Some(value) = value.as_ref().filter(|s| !s.is_empty()) {
            tags.push(vec![name.into(), value.clone()]);
        }
    }
    tags.push(vec!["client".into(), "nsyte".into()]);
    Template {
        kind,
        created_at,
        tags,
        content: String::new(),
    }
}

/// Build the canonical NIP-01 address for a site, including the root's empty identifier.
pub fn address(event: &Event) -> Result<String> {
    let identifier = match event.kind {
        ROOT_KIND => "",
        NAMED_KIND => event
            .tag("d")
            .filter(|s| !s.is_empty())
            .context("Named site manifest is missing d tag")?,
        kind => bail!("Unsupported manifest kind for site address: {kind}"),
    };
    Ok(format!("{}:{}:{identifier}", event.kind, event.pubkey))
}

fn tag_name(tag: &[String]) -> &str {
    tag.first().map_or("", String::as_str)
}

/// Return an existing aggregate hash or hash the sorted raw path lines.
/// Sorting UTF-16 code units matches JavaScript for non-BMP filenames too.
pub fn aggregate(event: &Event) -> Result<String> {
    let mut hashes = event
        .tags
        .iter()
        .filter(|tag| tag_name(tag) == "x" && tag.get(2).is_some_and(|s| s == "aggregate"));
    if let Some(tag) = hashes.next() {
        ensure!(
            hashes.next().is_none(),
            "Manifest contains multiple aggregate x tags"
        );
        ensure!(
            !tag[1].is_empty(),
            "Manifest aggregate x tag is missing a hash value"
        );
        return Ok(tag[1].clone());
    }

    let mut paths = event
        .tags
        .iter()
        .filter(|tag| tag_name(tag) == "path")
        .peekable();
    ensure!(
        paths.peek().is_some(),
        "Manifest must include at least one path tag"
    );
    for tag in paths {
        let valid = tag.len() >= 3 && !tag[1].is_empty() && !tag[2].is_empty();
        ensure!(valid, "Manifest contains an invalid path tag");
    }
    Ok(compute_nsite_aggregate_hash(&event.tags))
}

/// Create a snapshot from a root or named site. `None` inherits descriptive tags,
/// an empty override drops them, and a nonempty override replaces them once.
pub fn snapshot(
    source: &Event,
    title: Option<&str>,
    description: Option<&str>,
    created_at: u64,
) -> Result<Template> {
    ensure!(
        matches!(source.kind, ROOT_KIND | NAMED_KIND),
        "Snapshots can only be created from root or named site manifests"
    );
    let mut tags = vec![vec!["a".into(), address(source)?]];
    if let Some(origin) = source.tags.iter().find(|tag| tag_name(tag) == "A") {
        tags.push(origin.clone());
    }
    let mut overrides = [("title", title), ("description", description)];
    for tag in &source.tags {
        let name = tag_name(tag);
        if let Some((_, Some(value))) = overrides.iter_mut().find(|(key, _)| *key == name) {
            if !value.is_empty() {
                tags.push(vec![name.into(), (*value).into()]);
                // Skip any further occurrences of this overridden tag.
                *value = "";
            }
        } else if matches!(
            name,
            "app" | "description" | "path" | "relay" | "server" | "source" | "title"
        ) {
            tags.push(tag.clone());
        }
    }
    for (name, value) in overrides {
        if let Some(value) = value.filter(|s| !s.is_empty()) {
            tags.push(vec![name.into(), value.into()]);
        }
    }
    tags.push(vec!["x".into(), aggregate(source)?, "aggregate".into()]);
    tags.push(vec!["client".into(), "nsyte".into()]);
    Ok(Template {
        kind: SNAPSHOT_KIND,
        created_at,
        tags,
        content: String::new(),
    })
}
