//! Snapshot command. Resolve the author even in preview mode so discovery is
//! scoped to the signing identity, then sign only on a live publish.

use anyhow::{Context, Result, ensure};

use super::{snapshot, tag_name};
use crate::{Args, Config, Event, Template, auth, config, dry_run, relay, resolve, ui};

fn initial_relays(args: &Args, config: &Config) -> Result<Vec<String>> {
    let mut relays = match args.get("relays") {
        Some(value) => resolve::parse_relays_checked(value)?,
        None => config.relays.clone(),
    };
    if args.flag("use-fallbacks") || args.flag("use-fallback-relays") {
        relays.extend(crate::broadcast_relays());
        relays = crate::unique(relays);
    }
    ensure!(
        !relays.is_empty(),
        "No relays configured and fallbacks disabled."
    );
    Ok(relays)
}

fn tag_override<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    if args.flag(&format!("no-{name}")) {
        Some("")
    } else {
        args.get(name)
    }
}

fn summary(source: &Event, template: &Template) -> String {
    let value = |name| {
        template
            .tags
            .iter()
            .find(|tag| tag_name(tag) == name)
            .and_then(|tag| tag.get(1))
            .filter(|s| !s.is_empty())
    };
    let mut lines = vec![
        ui::gray(format!(
            "Source manifest: {}",
            ui::manifest_age(&source.id, source.created_at)
        )),
        ui::cyan(format!(
            "Aggregate hash: {}",
            ui::safe_text(value("x").expect("snapshots include an aggregate"))
        )),
        ui::cyan(format!("Snapshot kind: {}", template.kind)),
        ui::cyan(format!(
            "Snapshot created_at: {} ({})",
            template.created_at,
            ui::timestamp(template.created_at)
        )),
    ];
    for name in ["title", "description"] {
        if let Some(text) = value(name) {
            lines.push(ui::cyan(format!(
                "Snapshot {name}: {}",
                ui::safe_text(text)
            )));
        }
    }
    lines.join("\n")
}

/// Fetch the current site from trusted relays and preview or publish its snapshot.
pub async fn run(args: &Args) -> Result<()> {
    execute(args)
        .await
        .inspect_err(|error| ui::Logger::new("snapshot").error(error.to_string()))
}

/// Keep every trusted publish target, including relays that did not have the newest version.
fn snapshot_source(
    discovery: Result<relay::Trusted>,
    site_type: &str,
) -> Result<(Event, Vec<String>)> {
    let trusted = discovery?;
    let source = trusted
        .manifest
        .with_context(|| format!("No manifest found for {site_type}."))?;
    Ok((source.event, trusted.relays))
}

async fn execute(args: &Args) -> Result<()> {
    let config = config::load(args)?;
    let signer = auth::signer(args, &config).await?;
    let name = args
        .get("name")
        .or(config.id.as_deref())
        .filter(|s| !s.is_empty());
    let relays = initial_relays(args, &config)?;
    let site_type = match name {
        Some(name) => format!("named site \"{}\"", ui::safe_text(name)),
        None => "root site".to_owned(),
    };
    println!("{}", ui::section_header("Snapshot Source"));
    println!(
        "{}",
        ui::cyan(format!(
            "Fetching {site_type} manifest from relays: {}",
            ui::safe_text(&relays.join(", "))
        ))
    );

    let discovery = relay::trusted(&relays, signer.pubkey(), name).await;
    let (source, targets) = snapshot_source(discovery, &site_type)?;
    let template = snapshot(
        &source,
        tag_override(args, "title"),
        tag_override(args, "description"),
        args.timestamp(),
    )?;
    println!("{}\n", summary(&source, &template));

    if args.flag("dry-run") {
        dry_run::show(args, &[template], None)?;
        println!(
            "{}",
            ui::yellow("Dry run only: snapshot was not signed or published.")
        );
        return Ok(());
    }

    publish(&signer, &template, &targets, &site_type).await
}

/// A partial publish succeeds. A transport error retains its original diagnostic.
fn accepted_relays(result: Result<Vec<relay::Receipt>>) -> Result<Vec<String>> {
    let successful: Vec<_> = result?
        .into_iter()
        .filter(|receipt| receipt.ok)
        .map(|receipt| receipt.relay)
        .collect();
    ensure!(
        !successful.is_empty(),
        "Failed to publish snapshot event to any relay."
    );
    Ok(successful)
}

async fn publish(
    signer: &auth::Signer,
    template: &Template,
    relays: &[String],
    site_type: &str,
) -> Result<()> {
    println!("{}", ui::section_header("Publishing Snapshot"));
    let event = signer.sign(template).await?;
    let successful = accepted_relays(relay::publish(relays, &event).await)?;
    println!("{}", ui::green(format!("Created snapshot for {site_type}")));
    println!("{}", ui::cyan(format!("Snapshot event: {}", event.id)));
    println!(
        "{}",
        ui::gray(format!(
            "Published to {} relay(s): {}",
            successful.len(),
            successful.join(", ")
        ))
    );
    Ok(())
}

#[cfg(test)]
mod tests;
