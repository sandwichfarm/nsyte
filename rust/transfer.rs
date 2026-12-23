//! Single-file transfers and full-site downloads.

use crate::{
    Args, Config, Event, Exit, FileEntry, Template, auth, blossom, config, dry_run, files,
    manifest, relay, resolve, ui, unique,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use futures_util::future::join_all;
use std::path::Path;
use tokio::io::{AsyncWrite, AsyncWriteExt};

mod download;
#[cfg(test)]
mod tests;

/// Execute the three transfer commands, leaving the final error and exit code to the CLI.
pub async fn run(args: &Args) -> Result<()> {
    let result = match args.command.as_str() {
        "get" => get(args, &mut tokio::io::stdout()).await,
        "put" => put(args).await,
        "download" => download::run(args).await,
        _ => bail!("Unknown transfer command"),
    };
    result.map_err(|error| {
        if error.is::<Exit>() {
            return error;
        }
        let message = if args.command == "download" {
            anyhow!("Error downloading files: {error}")
        } else {
            error
        };
        ui::Logger::new(&args.command).error(message.to_string());
        message
    })
}

fn site_type(name: Option<&str>) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("named site \"{}\"", ui::safe_text(name)),
        _ => "root site".into(),
    }
}

/// Keep a trailing slash because it distinguishes a directory from a file in put.
fn normalize_path(path: &str) -> String {
    let mut result = String::from("/");
    for c in path.trim().chars() {
        if matches!(c, '/' | '\\') {
            if !result.ends_with('/') {
                result.push('/');
            }
        } else {
            result.push(c);
        }
    }
    result
}

fn matches_path(tag: &[String], normalized: &str) -> bool {
    matches!(tag, [key, path, ..] if key == "path" && normalize_path(path) == normalized)
}

/// Read the raw tags so a malformed matching tag can be distinguished from an absent path.
/// Prefer the first valid match even when a broken entry precedes it.
fn lookup<'a>(event: &'a Event, path: &str, site: &str) -> Result<&'a str> {
    let mut found = false;
    for tag in event.tags.iter().filter(|tag| matches_path(tag, path)) {
        found = true;
        if let Some(hash) = tag.get(2).filter(|hash| !hash.is_empty()) {
            return Ok(hash);
        }
    }
    if found {
        bail!("Invalid manifest entry for {}", ui::safe_text(path));
    }
    bail!("Path not found in {site}: {}", ui::safe_text(path))
}

/// Both download commands report author errors before checking CLI relay overrides.
async fn download_source(args: &Args, config: &Config) -> Result<(String, Vec<String>)> {
    let owner = resolve::pubkey(args, config).await?;
    let relays = match args.get("relays") {
        Some(value) => resolve::parse_relays_checked(value)?,
        None => resolve::relays(args, config, true),
    };
    Ok((owner, relays))
}

async fn get(args: &Args, stdout: &mut (dyn AsyncWrite + Unpin + Send)) -> Result<()> {
    let config = config::load(args)?;
    let (owner, relays) = download_source(args, &config).await?;
    let name = args.get("name");
    let site = site_type(name);
    let manifest = relay::manifest(&relays, &owner, name)
        .await?
        .with_context(|| format!("No manifest found for {site}."))?;
    let path = normalize_path(args.pos(0).context("A remote path is required.")?);
    let hash = lookup(&manifest.event, &path, &site)?;
    let path = ui::safe_text(&path);
    let servers = unique(
        resolve::servers(args, &config)
            .into_iter()
            .chain(manifest::servers(&manifest.event))
            .chain(resolve::user_servers(&owner).await)
            .filter(|s| !s.is_empty()),
    );
    ensure!(
        !servers.is_empty(),
        "No download servers found in options, manifest, or user server list."
    );

    for server in servers {
        // Unlike a site download, get only falls through on a missing or mismatched blob.
        let Some(data) = blossom::download_from(&server, hash).await? else {
            continue;
        };
        if let Some(output) = args.get("output").filter(|o| !o.is_empty()) {
            let target = Path::new(output);
            let parent = output_parent(target);
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(file_error("mkdir", parent))?;
            tokio::fs::write(target, data)
                .await
                .map_err(file_error("writefile", target))?;
            let output = ui::safe_text(output);
            println!("{}", ui::green(format!("Downloaded {path} to {output}")));
            let owner = resolve::display_name(&owner).await;
            println!("{}", ui::gray(format!("Site owner: {owner}")));
        } else {
            stdout.write_all(&data).await?;
            stdout.flush().await?;
        }
        return Ok(());
    }
    bail!("Unable to download {path} from any configured server.")
}

/// A bare filename belongs to the current directory and a root is its own dirname.
fn output_parent(target: &Path) -> &Path {
    let parent = target.parent().unwrap_or(target);
    if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    }
}

fn put_path(local: &str, remote: &str) -> String {
    let mut path = normalize_path(remote);
    if path.ends_with('/') || Path::new(&path).extension().is_none() {
        if !path.ends_with('/') {
            path.push('/');
        }
        path.push_str(local.rsplit(['/', '\\']).next().unwrap_or_default());
    }
    path
}

fn file_error<'a>(
    operation: &'static str,
    path: &'a Path,
) -> impl FnOnce(std::io::Error) -> anyhow::Error + 'a {
    move |error| {
        let path = ui::safe_text(&path.to_string_lossy());
        anyhow!("{error}: {operation} '{path}'")
    }
}

async fn load_file(local: &str, remote: &str) -> Result<(FileEntry, Vec<u8>)> {
    let resolved = std::path::absolute(local)?;
    let metadata = tokio::fs::metadata(&resolved)
        .await
        .map_err(file_error("stat", &resolved))?;
    ensure!(metadata.is_file(), "Local path is not a file: {local}");
    let bytes = tokio::fs::read(&resolved)
        .await
        .map_err(file_error("readfile", &resolved))?;
    let file = FileEntry {
        path: put_path(local, remote),
        sha256: files::hash(&bytes),
        size: bytes.len() as u64,
        content_type: files::content_type(local),
    };
    Ok((file, bytes))
}

fn updated_manifest(event: &Event, file: &FileEntry, created_at: u64) -> Template {
    let mut template = event.template();
    template.created_at = created_at;
    let path = normalize_path(&file.path);
    template.tags.retain(|tag| !matches_path(tag, &path));
    template
        .tags
        .push(vec!["path".into(), path, file.sha256.clone()]);
    template
}

/// Sign one authorization for the blob and use it across all of the site's servers.
async fn upload(
    servers: &[String],
    signer: &auth::Signer,
    file: &FileEntry,
    bytes: &[u8],
) -> Result<Vec<String>> {
    let log = ui::Logger::new("upload");
    log.info(format!(
        "Starting upload of 1 files to {} servers with 1 worker(s) per server",
        servers.len()
    ));
    let header = blossom::batch_auth(signer, std::slice::from_ref(file)).await?;
    log.info("Signed 1 batch auth token(s) for 1 files");
    let results = join_all(
        servers
            .iter()
            .map(|server| blossom::upload_authorized(server, bytes, file, &header, false, |_| {})),
    )
    .await;
    let successes = unique(
        servers
            .iter()
            .zip(results)
            .filter(|(_, result)| result.error.is_none())
            .map(|(server, _)| server.clone()),
    );
    if successes.is_empty() {
        log.info("\nFile upload errors:");
        log.error(format!(
            "Failed to upload {}: Failed to upload to any server",
            file.path
        ));
    }
    log.info(format!(
        "Upload completed: {} succeeded, {} failed",
        successes.len(),
        servers.len() - successes.len()
    ));
    ensure!(!successes.is_empty(), "Failed to upload to any server");
    Ok(successes)
}

fn put_summary(
    site: &str,
    local_file: &str,
    file: &FileEntry,
    id: &str,
    servers: &[String],
    relays: &[String],
) -> String {
    let targets = |urls: &[String]| {
        if urls.is_empty() {
            "none".into()
        } else {
            urls.join(", ")
        }
    };
    [
        ui::green(format!("Updated {site}: {}", file.path)),
        ui::gray(format!("Uploaded from: {local_file}")),
        ui::cyan(format!("Blob: {}", file.sha256)),
        ui::cyan(format!("Manifest: {id}")),
        ui::gray(format!("Servers: {}", targets(servers))),
        ui::gray(format!("Relays: {}", targets(relays))),
    ]
    .join("\n")
}

async fn put(args: &Args) -> Result<()> {
    let config = config::read(&config::path(args))?
        .context("No .nsite/config.json found. Run 'nsyte init' first.")?;
    let signer = auth::signer(args, &config).await?;
    let relays = resolve::relays(args, &config, true);
    let name = args.get("name");
    let site = site_type(name);
    let trusted = relay::trusted(&relays, signer.pubkey(), name).await?;
    let event = trusted
        .manifest
        .with_context(|| format!("No existing manifest found for {site}."))?
        .event;
    let local = args.pos(0).context("A local file is required.")?;
    let remote = args.pos(1).context("A remote path is required.")?;
    let (file, bytes) = load_file(local, remote).await?;
    if args.flag("dry-run") {
        let template = updated_manifest(&event, &file, args.timestamp());
        dry_run::show(args, &[template], Some(&event.pubkey))?;
        println!(
            "{}",
            ui::yellow("Dry run only: file was not uploaded and manifest was not published.")
        );
        return Ok(());
    }

    let mut servers = manifest::servers(&event);
    if servers.is_empty() {
        servers = resolve::user_servers(signer.pubkey()).await;
    }
    ensure!(
        !servers.is_empty(),
        "No upload servers found in the manifest or your Blossom server list."
    );
    ensure!(
        !trusted.relays.is_empty(),
        "No relays provided for publishing events. Events must be published to relays to make the files accessible."
    );
    let successful_servers = upload(&servers, &signer, &file, &bytes).await?;
    let updated = signer
        .sign(&updated_manifest(&event, &file, args.timestamp()))
        .await?;
    let receipts = relay::publish(&trusted.relays, &updated).await?;
    let successful_relays: Vec<_> = receipts
        .into_iter()
        .filter(|receipt| receipt.ok)
        .map(|receipt| receipt.relay)
        .collect();
    ensure!(
        !successful_relays.is_empty(),
        "Failed to publish updated site manifest."
    );
    println!(
        "{}",
        put_summary(
            &site,
            local,
            &file,
            &updated.id,
            &successful_servers,
            &successful_relays
        )
    );
    Ok(())
}
