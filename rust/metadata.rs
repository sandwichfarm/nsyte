//! NIP-89 announcements and optional deployment metadata.

mod drafts;
#[cfg(test)]
mod tests;

use std::{collections::HashSet, time::Duration};

use anyhow::{Result, ensure};
use futures_util::future::try_join_all;

use crate::{
    Args, Config, Event, Exit, Template,
    auth::{self, Signer},
    config, dry_run, relay, resolve,
    ui::{self, Logger, StatusDisplay},
    unique,
};

pub use drafts::templates;
use drafts::{Item, Mode, check_endpoints, deploy_items};

/// Publish optional deploy metadata independently, keeping the site deployment
/// intact if one of the user's additional events cannot be published.
pub async fn publish(
    args: &Args,
    config: &Config,
    signer: &Signer,
    relays: &[String],
) -> Result<()> {
    check_endpoints(args, config)?;
    let status = StatusDisplay::new();
    let items = deploy_items(args, config);
    if config.id.as_deref().is_some_and(|id| !id.is_empty())
        && items.iter().any(|item| *item != Item::Handler)
    {
        let message = "Profile, relay list, and server list can only be published from root sites (id must be null or empty)";
        status.error(message);
        Logger::new("metadata-publisher").error(message);
        return Ok(());
    }

    for item in items {
        publish_item(item, args, config, signer, relays, &status).await;
    }
    Ok(())
}

/// Publish NIP-89 app metadata without deploying site files.
pub async fn run(args: &Args) -> Result<()> {
    let status = StatusDisplay::new();
    match announce(args, &status, &mut auth::prompt::read).await {
        Err(error) if !error.is::<Exit>() => {
            status.error(format!("Failed to announce: {error}"));
            Logger::new("announce").error(format!("Announce command failed: {error}"));
            Err(Exit(1).into())
        }
        result => result,
    }
}

async fn announce(
    args: &Args,
    status: &StatusDisplay,
    ask: &mut (dyn FnMut(&str, bool) -> Result<String> + Send),
) -> Result<()> {
    let Some(config) = config::read(&config::path(args))? else {
        eprintln!("{}", ui::red("No nsyte project found in this directory."));
        eprintln!(
            "{}",
            ui::yellow("Run 'nsyte init' to create a new project.")
        );
        return Err(Exit(1).into());
    };

    let mut items = Vec::new();
    if args.flag("all") || args.flag("publish-app-handler") {
        items.push(Item::Handler);
    }
    if args.flag("all") || args.flag("publish-app-recommendation") {
        items.push(Item::Recommendation);
    }
    if items.is_empty() {
        eprintln!("{}", ui::red("No publish options specified."));
        eprintln!(
            "{}",
            ui::yellow("Use --publish-app-handler, --publish-app-recommendation, or --all")
        );
        return Err(Exit(1).into());
    }

    // The announce preview is the unsigned handler only. Recommendations
    // require the publisher's identity, which a preview never resolves.
    if args.flag("dry-run") {
        let Ok(drafts) = Item::Handler.events(args, &config, "", Mode::Preview) else {
            eprintln!(
                "{}",
                ui::yellow("No events to preview. Check your app handler configuration.")
            );
            return Err(Exit(1).into());
        };
        return dry_run::show(args, &drafts, None);
    }

    // Prompt before painting the status line so it cannot hide the input.
    let input = auth::prompt::resolve(args, &config, ask).await?;
    let log = Logger::new("announce");
    status.update("Initializing signer...");
    log.debug("Creating signer...");
    let signer = match auth::signer_from_input(input, &config).await {
        Ok(signer) => signer,
        Err(error) => {
            eprintln!("{}", ui::red(format!("Failed to create signer: {error}")));
            return Err(Exit(1).into());
        }
    };
    log.debug("Signer creation completed");
    status.update("Preparing to publish metadata...");
    status.update("Discovering user metadata...");
    let pubkey = signer.pubkey();
    let (outboxes, name) = tokio::join!(resolve::outboxes(pubkey), resolve::display_name(pubkey));
    status.update(format!("Discovering outboxes for {name}..."));
    log.debug(format!(
        "Discovered {} relays from user's relay list",
        outboxes.len()
    ));
    let relays = unique(
        config
            .relays
            .iter()
            .cloned()
            .chain(resolve::discovery_relays())
            .chain(outboxes),
    );

    let mut successes = 0;
    for &item in &items {
        status.update(format!("Publishing {}...", item.name()));
        if let Some(count) = publish_item(item, args, &config, &signer, &relays, status).await {
            successes += 1;
            status.add_message(ui::green(format!(
                "✓ {} published to {count} relays",
                item.title()
            )));
        }
    }
    status.clear();
    println!("\n{}", ui::bold("Announcement Summary:"));
    let total = items.len();
    let summary = format!("Successfully published {successes}/{total} items");
    if successes < total {
        println!("{}", ui::red(summary));
        return Err(Exit(1).into());
    }
    println!("{}", ui::green(summary));
    Ok(())
}

async fn publish_item(
    item: Item,
    args: &Args,
    config: &Config,
    signer: &Signer,
    relays: &[String],
    status: &StatusDisplay,
) -> Option<usize> {
    let log = Logger::new("metadata-publisher");
    status.update(match item {
        Item::Handler => "Publishing NIP-89 app handler...",
        Item::Recommendation => "Publishing NIP-89 app recommendation...",
        Item::Profile => "Publishing profile (kind 0)...",
        Item::RelayList => "Publishing relay list (kind 10002)...",
        Item::ServerList => "Publishing Blossom server list (kind 10063)...",
    });

    let drafts = match item.events(args, config, signer.pubkey(), Mode::Publish) {
        Ok(events) => events,
        Err(error) => {
            let message = match item {
                Item::Handler | Item::Recommendation => error.to_string(),
                _ => format!("Failed to publish {}: {error}", item.name()),
            };
            status.error(&message);
            log.error(message);
            return None;
        }
    };

    let count = match send(&drafts, relays, signer).await {
        Ok(count) => count,
        Err(error) => {
            status.error(format!("Failed to publish {}: {error}", item.name()));
            log.error(format!("{} publication error: {error}", item.title()));
            return None;
        }
    };

    match item {
        Item::Handler | Item::Recommendation => {
            let (label, key) = if item == Item::Handler {
                ("App handler", "k")
            } else {
                ("App recommendations", "d")
            };
            let kinds = drafts
                .iter()
                .flat_map(|event| &event.tags)
                .filter(|tag| tag[0] == key)
                .map(|tag| tag[1].as_str())
                .collect::<Vec<_>>()
                .join(", ");
            status.success(format!("{label} published for kinds: {kinds}"));
        }
        _ => {
            status.success(format!(
                "{} published successfully to {count} relay(s)",
                item.title()
            ));
            match item {
                Item::RelayList => log.info(format!(
                    "Published {} relays to relay list",
                    config.relays.len()
                )),
                Item::ServerList => log.info(format!(
                    "Published {} servers to server list",
                    config.servers.len()
                )),
                _ => log.info(format!("Published profile: {}", drafts[0].content)),
            }
        }
    }
    Some(count)
}

/// Sign the complete batch first so a refused signature prevents publication.
async fn send(drafts: &[Template], relays: &[String], signer: &Signer) -> Result<usize> {
    ensure!(!relays.is_empty(), "No relays provided for publishing");
    ensure!(
        !relays.iter().any(|url| config::has_url_credentials(url)),
        "Publishing relay URLs must not contain credentials."
    );
    let events = try_join_all(drafts.iter().map(|draft| signer.sign(draft))).await?;
    deliver(&events, relays).await
}

/// Every recommendation needs an acknowledgement from at least one relay.
async fn deliver(events: &[Event], relays: &[String]) -> Result<usize> {
    let log = Logger::new("nostr");
    let mut accepted = HashSet::new();
    let mut failures = 0;
    for event in events {
        // Report one aggregate outcome for a recommendation batch.
        let receipts =
            relay::publish_with_progress(relays, event, Duration::from_secs(15), |_| {}).await?;
        if !receipts.iter().any(|receipt| receipt.ok) {
            failures += 1;
        }
        accepted.extend(receipts.into_iter().filter(|r| r.ok).map(|r| r.relay));
    }
    ensure!(
        failures == 0,
        "No relay accepted {failures} of {} events",
        events.len()
    );
    log.info(format!(
        "Successfully published to {} relays",
        accepted.len()
    ));
    Ok(accepted.len())
}
