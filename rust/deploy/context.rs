//! Resolve deploy options without touching a signer until after the dry-run exit.

use crate::config::prompt;
use crate::{
    Args, Config,
    auth::{self, Signer},
    bunker, config, manifest, resolve, ui,
};
use anyhow::{Context, Result, bail, ensure};
use zeroize::Zeroizing;

const NO_SIGNER: &str = "No valid signing method could be initialized. Please provide --sec with nsec, nbunksec, bunker URL, or hex key, or configure a bunker in .nsite/config.json.";

#[derive(Debug, thiserror::Error)]
#[error("Deploy command failed: {0}")]
pub(super) struct CommandError(anyhow::Error);

#[derive(Debug, thiserror::Error)]
#[error("{reason}\n\n  Suggestion: {hint}")]
pub(super) struct InvalidId {
    pub reason: String,
    hint: String,
}

pub(super) struct Project {
    pub config: Config,
    credentials: Option<(Zeroizing<String>, Option<Signer>)>,
}

impl Project {
    pub async fn load(args: &Args) -> Result<Self> {
        Self::load_with(args, config::setup_with_secret).await
    }

    async fn load_with(
        args: &Args,
        setup: impl AsyncFnOnce(&Args) -> Result<(Config, Option<String>)>,
    ) -> Result<Self> {
        let project = if args.flag("no-config") {
            None
        } else {
            config::read_with_gateway_default(&config::path(args)).map_err(CommandError)?
        };
        let missing = project.is_none();
        let mut config = project.unwrap_or_else(|| Config {
            gateway_hostnames: vec!["nsite.lol".into()],
            ..Config::default()
        });
        let mut credentials = auth::input(args, &config)
            .await?
            .map(|(secret, signer)| (Zeroizing::new(secret), signer));
        if !args.flag("no-config")
            && !args.flag("non-interactive")
            && (missing || (credentials.is_none() && config.bunker_pubkey.is_none()))
        {
            let log = ui::Logger::new("deploy");
            log.info(if missing {
                "No .nsite/config.json found, running initial project setup."
            } else {
                "Project is configured but no signing method found (CLI key, CLI bunker, or configured bunker). Running key setup..."
            });
            let (mut setup, key) = setup(args).await?;
            // Setup edits signing/site fields. Preserve deployment's distinction
            // between an omitted gateway list and an intentionally empty one.
            if setup.gateway_hostnames.is_empty() {
                setup.gateway_hostnames = config.gateway_hostnames;
            }
            config = setup;
            credentials = credentials.or(key.map(|key| (Zeroizing::new(key), None)));
        }
        let mut project = Self {
            config,
            credentials,
        };
        project.apply(args)?;
        Ok(project)
    }

    fn apply(&mut self, args: &Args) -> Result<()> {
        let config = &mut self.config;
        let servers = args.get("servers").filter(|s| !s.is_empty());
        let relays = args.get("relays").filter(|s| !s.is_empty());
        if !args.flag("no-config") && args.flag("non-interactive") {
            ensure!(
                servers.is_some() || !config.servers.is_empty(),
                "Missing servers: Provide --servers or configure in .nsite/config.json."
            );
            ensure!(
                relays.is_some() || !config.relays.is_empty(),
                "Missing relays: Provide --relays or configure in .nsite/config.json."
            );
            if self.credentials.is_none() {
                ensure!(
                    config.bunker_pubkey.is_some(),
                    "Missing signing key: For non-interactive mode, provide --sec, or ensure a bunker is configured in .nsite/config.json."
                );
                ui::Logger::new("deploy").info(
                    "No direct key/nsec on CLI. Will attempt to use configured bunker for non-interactive mode."
                );
            }
        }

        // Keep the advertised servers separate from discovery. Discovering a
        // kind 10063 must never send a site's bytes to unconfigured servers.
        if servers.is_some() {
            config.servers = resolve::servers(args, config);
        }
        if !args.flag("dry-run") {
            config.servers = crate::unique(std::mem::take(&mut config.servers));
        }
        if let Some(relays) = relays {
            config.relays = resolve::parse_relays_checked(relays).map_err(CommandError)?;
        }
        // --no-config parses explicit targets before checking for credentials.
        if args.flag("no-config") {
            ensure!(
                self.credentials.is_some(),
                "Missing signing key: --no-config requires --sec for authentication."
            );
        }
        ensure!(
            !config.servers.is_empty(),
            "Servers configuration is missing or empty."
        );
        ensure!(
            !config.relays.is_empty(),
            "Relays configuration is missing or empty."
        );
        if let Some(path) = args.get("fallback").filter(|p| !p.is_empty()) {
            config.fallback = Some(path.to_owned());
        }
        if let Some(name) = args.get("name") {
            config.id = Some(name.to_owned());
        }
        config.id = config.id.take().filter(|s| !s.is_empty());

        if !args.flag("non-interactive")
            && !args.flag("no-config")
            && (servers.is_some() || relays.is_some() || args.get("name").is_some())
        {
            println!(
                "{}",
                ui::blue(
                    "  Tip: Use -i/--non-interactive to skip interactive prompts when using CLI flags.\n"
                )
            );
        }
        if let Some(id) = &config.id
            && let Err(error) = manifest::validate_id(id)
        {
            let suggestion = if id.ends_with('-') {
                let stripped = id.trim_end_matches('-');
                if stripped.is_empty() {
                    "site".to_owned()
                } else {
                    stripped.to_owned()
                }
            } else {
                manifest::suggest_id(id)
            };
            let suggestion = ui::safe_text(&suggestion);
            let hint = if args.get("name").is_some() {
                format!("Use \"--name {suggestion}\" instead.")
            } else {
                format!("Update .nsite/config.json: \"id\": \"{suggestion}\"")
            };
            bail!(InvalidId {
                reason: ui::safe_text(&error.to_string()),
                hint
            });
        }
        Ok(())
    }

    pub async fn signer(&mut self, args: &Args) -> Result<Signer> {
        // Pairing is lazy. It must not prompt or open a session when a
        // supplied secret or the stored session is usable.
        let pairing = pair(
            prompt::select,
            prompt::input,
            prompt::secret,
            auth::initiate_nostr_connect,
        );
        self.signer_with(
            args,
            bunker::lookup,
            pairing,
            prompt::confirm,
            bunker::store_as,
        )
        .await
    }

    async fn signer_with(
        &mut self,
        args: &Args,
        lookup: impl AsyncFnOnce(&str) -> Result<Option<String>>,
        pairing: impl Future<Output = Result<Signer>>,
        confirm: impl FnOnce(&str, bool) -> Result<bool>,
        store: impl AsyncFnOnce(&str, &str) -> Result<()>,
    ) -> Result<Signer> {
        if let Some((mut secret, checked)) = self.credentials.take() {
            let input = Some((std::mem::take(&mut *secret), checked));
            match auth::signer_from_input(input, &self.config).await {
                Ok(signer) => return Ok(signer),
                Err(_) if self.config.bunker_pubkey.is_none() => bail!(NO_SIGNER),
                Err(_) => ui::Logger::new("deploy").warn(
                    "Unable to initialize the provided signer. Attempting to use the configured bunker."
                ),
            }
        }
        let key = self.config.bunker_pubkey.as_deref().context(NO_SIGNER)?;
        let short = ui::truncate(key);
        ui::Logger::new("deploy").info(format!(
            "Attempting to use configured bunker (pubkey: {short}) for signing..."
        ));
        if let Some(stored) = lookup(key).await?.map(Zeroizing::new) {
            let guidance = if args.flag("non-interactive") {
                "In non-interactive mode, cannot re-prompt. Please check bunker or provide key via CLI."
            } else {
                "The stored secret may be invalid. Consider re-configuring the bunker connection."
            };
            return auth::from_secret(&stored).await.map_err(|error| {
                anyhow::anyhow!("Failed to use stored nbunksec for configured bunker {short}: {error}. {guidance}")
            });
        }
        let message = format!("No stored secret (nbunksec) found for configured bunker: {short}");
        ensure!(
            !args.flag("non-interactive"),
            "{message} In non-interactive mode, cannot prompt for new bunker details. Please run interactively or provide key/nbunksec via CLI."
        );
        ui::Logger::new("deploy").info(format!("{message} Attempting to reconnect..."));
        println!("{}", ui::yellow(format!("\n{message}")));
        println!("{}", ui::cyan("Let's reconnect to your bunker:\n"));
        let signer = pairing.await?;
        save_pairing(args, &mut self.config, &signer, confirm, store).await?;
        Ok(signer)
    }
}

/// A missing local connection token can be replaced without running setup again.
async fn pair(
    select: impl FnOnce(&str, &[&str]) -> Result<usize>,
    mut input: impl FnMut(&str, &[&str]) -> Result<String>,
    mut secret: impl FnMut(&str) -> Result<Zeroizing<String>>,
    qr: impl AsyncFnOnce(&str, &[String]) -> Result<Signer>,
) -> Result<Signer> {
    let choice = select(
        "How would you like to reconnect to your bunker?",
        &[
            "Scan QR Code (Nostr Connect)",
            "Enter Bunker URL manually",
            "Cancel",
        ],
    )?;
    match choice {
        0 => {
            let relays = loop {
                let input = input(
                    "Enter relays (comma-separated), or press Enter for default (wss://relay.nsec.app):",
                    &[],
                )?;
                if input.split(',').any(config::has_url_credentials) {
                    eprintln!("{}", ui::red("Remove credentials from relay URLs."));
                    continue;
                }
                match resolve::parse_relays_checked(&input) {
                    Ok(relays) if relays.is_empty() => break vec!["wss://relay.nsec.app".into()],
                    Ok(relays) => break relays,
                    Err(error) => {
                        eprintln!("{}", ui::red(ui::safe_text(ui::redact(&error.to_string()))))
                    }
                }
            };
            println!(
                "{}",
                ui::cyan(format!(
                    "Initiating Nostr Connect as 'nsyte' on relays: {}",
                    ui::display_urls(&relays)
                ))
            );
            qr("nsyte", &relays).await
        }
        1 => {
            let url = loop {
                let url = secret("Enter the bunker URL (bunker://...):")?;
                if url.trim().starts_with("bunker://") {
                    break url;
                }
                eprintln!(
                    "{}",
                    ui::red(
                        "Bunker URL must start with bunker:// (format: bunker://<pubkey>?relay=...)"
                    )
                );
            };
            println!("{}", ui::cyan("Connecting to bunker via URL..."));
            auth::from_secret(url.trim()).await
        }
        _ => bail!(
            "Failed to reconnect to bunker. Please provide a key/nbunksec via CLI or run 'nsyte init' to reconfigure."
        ),
    }
}

async fn save_pairing(
    args: &Args,
    config: &mut Config,
    signer: &Signer,
    confirm: impl FnOnce(&str, bool) -> Result<bool>,
    store: impl AsyncFnOnce(&str, &str) -> Result<()>,
) -> Result<()> {
    let key = signer.pubkey();
    let previous = config.bunker_pubkey.as_deref().unwrap_or_default();
    if key != previous {
        println!(
            "{}",
            ui::yellow(format!(
                "Warning: Connected bunker pubkey ({}) does not match configured pubkey ({}).",
                ui::truncate(key),
                ui::truncate(previous)
            ))
        );
        ensure!(
            confirm("Do you want to continue with this different bunker?", false)?,
            "Failed to reconnect to bunker."
        );
    }
    // A failed credential write must leave the saved project usable.
    let encoded = Zeroizing::new(signer.nbunksec()?);
    store(key, &encoded).await?;
    if key != previous {
        // Do not write CLI overrides to the saved project while reconnecting.
        let path = config::path(args);
        let mut saved = config::read(&path)?.context("Project config no longer exists")?;
        saved.bunker_pubkey = Some(key.into());
        config::save(&path, &saved)?;
        config.bunker_pubkey = saved.bunker_pubkey;
    }
    println!(
        "{}",
        ui::green("✓ Successfully reconnected to bunker and saved credentials.")
    );
    Ok(())
}

#[cfg(test)]
mod tests;
