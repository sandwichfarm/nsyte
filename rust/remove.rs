//! Site removal. A delete publishes first and may also remove blobs. An
//! undeploy always attempts blob removal before requesting manifest deletion.

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Result, anyhow};
use reqwest::StatusCode;
use rustic_applesauce::factory::{DeleteFactory, DeleteTarget};

use crate::{
    Args, Config, Event, Exit, Template,
    auth::{self, Signer},
    blossom, config, dry_run, relay, resolve,
    ui::{
        Logger, bold, bright_blue, cyan, dim, gray, green, magenta, manifest_age, red, safe_text,
        section_header, yellow,
    },
    unique,
};

#[cfg(test)]
mod tests;

// A terminal owns its line editor. Otherwise read confirmations from the
// provided stream, including when stdout is redirected.
type PipedInput<'a> = Option<&'a mut (dyn BufRead + Send)>;
type Output<'a> = &'a mut (dyn Write + Send);

const NO_RELAYS: &str =
    "No relays configured. Please specify with --relays or configure in .nsite/config.json";
const RELAY_NOTE: &str = "Note: Relays may take time to process deletions, and some relays may not honor delete requests.";

/// Build a NIP-09 template. Full events include their kind and, for replaceable
/// events, the address covering older versions. Bare IDs only add an e tag.
pub async fn delete_template(
    targets: impl IntoIterator<Item = impl Into<DeleteTarget>>,
    created_at: u64,
) -> Result<Template> {
    let draft = DeleteFactory::from_events(targets)
        .client_tag("nsyte", None)
        .created(created_at)
        .await?;
    Ok(draft.try_into()?)
}

/// Run either destructive command with the normal terminal streams.
pub async fn run(args: &Args) -> Result<()> {
    let log = Logger::new(&args.command);
    log.debug("Reading project file...");
    let piped = !(io::stdin().is_terminal() && io::stdout().is_terminal());
    let mut reader = io::BufReader::new(io::stdin());
    let input: PipedInput<'_> = piped.then_some(&mut reader);
    match execute(args, input, &mut io::stdout()).await {
        Err(error) if !error.is::<Exit>() => {
            let context = if args.command == "undeploy" {
                "Error undeploying"
            } else {
                "Error deleting"
            };
            let message = format!("{context}: {error}");
            log.error(&message);
            Err(anyhow!(message))
        }
        result => result,
    }
}

fn fail(out: Output<'_>, message: impl AsRef<str>) -> Result<()> {
    writeln!(out, "{}", red(message))?;
    Err(Exit(1).into())
}

async fn execute(args: &Args, input: PipedInput<'_>, out: Output<'_>) -> Result<()> {
    writeln!(
        out,
        "{}",
        bold(magenta(format!("\nnsyte {}\n", args.command)))
    )?;
    let Some(config) = config::read(&config::path(args))? else {
        return fail(
            out,
            "No .nsite/config.json found. Please run 'nsyte init' first.",
        );
    };
    let target = Target::new(args, &config);
    let relays = resolve::relays(args, &config, false);
    if !target.undeploy && relays.is_empty() {
        return fail(out, NO_RELAYS);
    }
    let signer = match auth::signer(args, &config).await {
        Err(error) if !error.is::<Exit>() => {
            return fail(out, format!("Failed to create signer: {error}"));
        }
        result => result?,
    };
    if relays.is_empty() {
        return fail(out, NO_RELAYS);
    }
    target.check_identity(args, &config, signer.pubkey(), out)?;

    let user = resolve::display_name(signer.pubkey()).await;
    target.configuration(out, &user, &relays)?;
    let trusted = relay::trusted(&relays, signer.pubkey(), target.name).await?;
    let Some(seen) = trusted.manifest else {
        let message = if target.undeploy {
            format!("No manifest event found for {}.", target.label)
        } else if target.name.is_some() {
            format!("No manifest event found for {}", target.label)
        } else {
            "No root site manifest event found.".into()
        };
        return fail(out, message);
    };
    let manifest = &seen.event;
    let hashes = target.preview(out, manifest, trusted.relays.len())?;

    if args.flag("dry-run") {
        let draft =
            delete_template([rustic_applesauce::Event::from(manifest)], args.timestamp()).await?;
        dry_run::show(args, &[draft], None)?;
        if target.include_blobs {
            writeln!(
                out,
                "{}",
                yellow(format!(
                    "Dry run only: {} blob(s) would be deleted from {} server(s).",
                    hashes.len(),
                    target.servers.len()
                ))
            )?;
        }
        writeln!(
            out,
            "{}",
            yellow("Dry run only: delete event was not signed or published.")
        )?;
        return Ok(());
    }

    if !args.flag("yes") && !target.confirm(input, out)? {
        let message = if target.undeploy {
            "Undeploy cancelled."
        } else {
            "Delete cancelled."
        };
        writeln!(out, "{}", yellow(message))?;
        return Ok(());
    }

    if target.undeploy {
        target.remove_blobs(out, &signer, &hashes).await?;
    }
    // The full trusted set includes outboxes and relays announced in the
    // manifest, including peers that did not have this particular version.
    let published = target
        .publish(out, &signer, manifest, &trusted.relays)
        .await?;
    if !target.undeploy && target.include_blobs {
        target.remove_blobs(out, &signer, &hashes).await?;
    }
    if !published {
        return Err(Exit(1).into());
    }
    Ok(())
}

struct Target<'a> {
    name: Option<&'a str>,
    label: String,
    undeploy: bool,
    include_blobs: bool,
    servers: Vec<String>,
}

impl<'a> Target<'a> {
    fn new(args: &'a Args, config: &Config) -> Self {
        // A configured deploy ID is never an implicit deletion target.
        let name = args.get("name").filter(|name| !name.is_empty());
        let label = match name {
            Some(name) => format!("named site \"{}\"", safe_text(name)),
            None => "root site".into(),
        };
        let undeploy = args.command == "undeploy";
        let include_blobs = undeploy || args.flag("include-blobs");
        let servers = if !include_blobs {
            Vec::new()
        } else if !undeploy && args.get("servers") == Some("") {
            config.servers.clone()
        } else {
            resolve::servers(args, config)
        };
        Self {
            name,
            label,
            undeploy,
            include_blobs,
            servers,
        }
    }

    fn check_identity(
        &self,
        args: &Args,
        config: &Config,
        pubkey: &str,
        out: Output<'_>,
    ) -> Result<()> {
        // For named deletes the project account is the expected author unless
        // the user explicitly supplied an identity. Reuse the open signer so a
        // one-use bunker credential isn't redeemed twice.
        if !self.undeploy
            && self.name.is_some()
            && args.get("sec").is_none_or(str::is_empty)
            && !args.flag("prompt-sec")
            && config.bunker_pubkey.as_deref().is_some_and(|p| p != pubkey)
        {
            return fail(out, "Pubkey mismatch between resolved pubkey and signer");
        }
        Ok(())
    }

    fn configuration(&self, out: Output<'_>, user: &str, relays: &[String]) -> io::Result<()> {
        writeln!(out, "{}", section_header("Configuration"))?;
        let user = cyan(safe_text(user));
        let relays = cyan(safe_text(&relays.join(", ")));
        let servers = cyan(safe_text(&self.servers.join(", ")));
        let fetching = if self.undeploy {
            writeln!(out, "  User:    {user}")?;
            writeln!(out, "  Relays:  {relays}")?;
            if !self.servers.is_empty() {
                writeln!(out, "  Servers: {servers}")?;
            }
            if let Some(name) = self.name {
                writeln!(out, "  Site:    {}", cyan(safe_text(name)))?;
            }
            format!("\nFetching manifest for {}...", self.label)
        } else {
            writeln!(out, "User: {user}")?;
            writeln!(out, "Relays: {relays}")?;
            if let Some(name) = self.name {
                writeln!(out, "Site: {}", cyan(safe_text(name)))?;
                format!("\nFetching site manifest for {}...", self.label)
            } else {
                if !self.servers.is_empty() {
                    writeln!(out, "Blossom Servers: {servers}")?;
                }
                "\nFetching root site manifest...".into()
            }
        };
        writeln!(out, "{}", cyan(fetching))
    }

    fn preview(
        &self,
        out: Output<'_>,
        manifest: &Event,
        relay_count: usize,
    ) -> io::Result<Vec<String>> {
        writeln!(
            out,
            "{}",
            gray(format!(
                "Found manifest event: {}",
                manifest_age(&manifest.id, manifest.created_at)
            ))
        )?;
        // Preserve the manifest's ordering and count aliases as files, while
        // signing and deleting each distinct blob only once per server.
        let paths: Vec<_> = manifest
            .tags
            .iter()
            .filter(|tag| tag.first().is_some_and(|key| key == "path"))
            .collect();
        let hashes = unique(
            paths
                .iter()
                .filter_map(|tag| tag.get(2))
                .filter(|s| !s.is_empty())
                .cloned(),
        );
        let warning = if self.undeploy {
            format!(
                "\n⚠ This will delete {} blobs from {} servers and remove the site manifest from {} relays.",
                bold(hashes.len().to_string()),
                bold(self.servers.len().to_string()),
                bold(relay_count.to_string())
            )
        } else {
            format!(
                "\n⚠️  This will delete {} ({} files):",
                self.label,
                paths.len()
            )
        };
        writeln!(out, "{}", yellow(warning))?;
        for tag in paths.iter().take(5) {
            let path = tag.get(1).map_or("undefined", String::as_str);
            writeln!(out, "  - {}", safe_text(path))?;
        }
        if paths.len() > 5 {
            writeln!(out, "  ... and {} more files", paths.len() - 5)?;
        }
        Ok(hashes)
    }

    fn confirm(&self, input: PipedInput<'_>, out: Output<'_>) -> Result<bool> {
        let expected = self.name.unwrap_or("undeploy");
        let question = if self.undeploy {
            writeln!(out)?;
            format!("Type \"{}\" to confirm", safe_text(expected))
        } else {
            let subject = if self.name.is_some() {
                "this site"
            } else {
                "the root site"
            };
            format!("Are you sure you want to delete {subject}? This cannot be undone.")
        };

        // Use the shared line editor on an interactive terminal. A pipe needs
        // a normal buffered read, and EOF can never mean agreement.
        let Some(input) = input else {
            if self.undeploy {
                return Ok(config::prompt::input(&question, &[])? == expected);
            }
            return config::prompt::confirm(&question, false);
        };
        confirm_piped(&question, self.undeploy.then_some(expected), input, out)
    }

    async fn publish(
        &self,
        out: Output<'_>,
        signer: &Signer,
        manifest: &Event,
        relays: &[String],
    ) -> Result<bool> {
        let message = if self.undeploy {
            "\nCreating delete event for site manifest..."
        } else {
            "\nCreating delete event..."
        };
        writeln!(out, "{}", cyan(message))?;
        // Live NIP-09 requests use the actual deletion time. --created-at is
        // used for previews, never for backdating a real removal.
        let draft =
            delete_template([rustic_applesauce::Event::from(manifest)], crate::now()).await?;
        let event = signer.sign(&draft).await?;
        writeln!(out, "{}", cyan("Publishing delete event to relays..."))?;
        let success = relay::publish(relays, &event)
            .await
            .is_ok_and(|receipts| receipts.iter().any(|receipt| receipt.ok));
        if self.undeploy {
            writeln!(out, "{}", section_header("\nResults"))?;
        }
        if success {
            let action = if self.undeploy {
                "✓ Successfully removed"
            } else {
                "\n✓ Successfully deleted"
            };
            writeln!(
                out,
                "{}",
                green(format!("{action} {} from relays", self.label))
            )?;
        } else {
            let prefix = if self.undeploy { "" } else { "\n" };
            writeln!(
                out,
                "{}",
                red(format!(
                    "{prefix}✗ Failed to publish delete event to some or all relays"
                ))
            )?;
        }
        if success || self.undeploy {
            writeln!(out, "{}", dim(RELAY_NOTE))?;
        }
        Ok(success)
    }

    async fn remove_blobs(
        &self,
        out: Output<'_>,
        signer: &Signer,
        hashes: &[String],
    ) -> Result<()> {
        if self.servers.is_empty() {
            if self.undeploy {
                writeln!(
                    out,
                    "{}",
                    yellow("\nNo blossom servers configured. Skipping blob deletion.")
                )?;
            } else if self.name.is_some() {
                writeln!(
                    out,
                    "{}",
                    yellow("No blossom servers configured for blob deletion.")
                )?;
            }
            return Ok(());
        }
        if !self.undeploy {
            writeln!(
                out,
                "{}",
                cyan("\n🌸 Deleting blobs from blossom servers...")
            )?;
        }
        if hashes.is_empty() {
            let message = if self.undeploy {
                "\nNo blob hashes found in manifest. Skipping blob deletion."
            } else if self.name.is_some() {
                "No blob hashes found in manifest."
            } else {
                "No blob hashes found in events."
            };
            writeln!(out, "{}", yellow(message))?;
            return Ok(());
        }
        if self.undeploy {
            writeln!(out, "{}", cyan("\nDeleting blobs from blossom servers..."))?;
        } else {
            writeln!(
                out,
                "Found {} unique blobs to delete",
                bold(hashes.len().to_string())
            )?;
        }

        let auth = blossom::delete_auth(signer, hashes, self.undeploy).await?;
        let mut deleted = 0;
        let mut failed = 0;
        for server in &self.servers {
            writeln!(
                out,
                "{}",
                cyan(format!("\nDeleting from {}...", safe_text(server)))
            )?;
            for hash in hashes {
                let short = safe_text(&hash.chars().take(8).collect::<String>());
                let result = blossom::delete_authorized(server, hash, &auth[hash]).await;
                let message = match result {
                    Ok(response) if response.status().is_success() => {
                        deleted += 1;
                        green(format!("  ✓ Deleted {short}..."))
                    }
                    Ok(response) if response.status() == StatusCode::NOT_FOUND => {
                        dim(format!("  - Not found {short}..."))
                    }
                    Ok(response) => {
                        failed += 1;
                        let status = response.status().as_u16();
                        let body = response.text().await.unwrap_or_default();
                        let detail = if body.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", safe_text(&body))
                        };
                        red(format!(
                            "  ✗ Failed to delete {short}... ({status}{detail})"
                        ))
                    }
                    Err(error) => {
                        failed += 1;
                        red(format!("  ✗ Error deleting {short}...: {error}"))
                    }
                };
                writeln!(out, "{message}")?;
            }
        }

        writeln!(out, "{}", cyan("\nBlob deletion summary:"))?;
        if deleted > 0 {
            writeln!(out, "{}", green(format!("  ✓ {deleted} blobs deleted")))?;
        }
        if failed > 0 {
            writeln!(out, "{}", red(format!("  ✗ {failed} deletions failed")))?;
        }
        Ok(())
    }
}

/// Confirm without a terminal editor, accepting the same responses as Cliffy.
fn confirm_piped(
    question: &str,
    expected: Option<&str>,
    input: &mut dyn BufRead,
    out: Output<'_>,
) -> Result<bool> {
    let hint = if expected.is_some() {
        String::new()
    } else {
        dim(" (y/N)")
    };
    let question = bold(question);
    let pointer = if cfg!(windows) { "»" } else { "›" };
    loop {
        write!(
            out,
            "{}{question}{hint} {} ",
            yellow("? "),
            bright_blue(pointer)
        )?;
        out.flush()?;
        let mut answer = String::new();
        if input.read_line(&mut answer)? == 0 {
            return Ok(false);
        }
        let answer = answer
            .strip_suffix("\r\n")
            .or_else(|| answer.strip_suffix('\n'))
            .unwrap_or(&answer);
        if let Some(expected) = expected {
            return Ok(answer.trim() == expected);
        }
        match answer.to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "" | "n" | "no" => return Ok(false),
            _ => {
                let cross = if cfg!(windows) { "× " } else { "✘ " };
                writeln!(out, "{}", red(format!("{}Invalid answer.", bold(cross))))?;
            }
        }
    }
}
