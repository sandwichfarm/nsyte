use std::{
    io::{self, Write},
    path::Path,
};

use anyhow::{Result, bail, ensure};
use nostr::Keys;
use serde_json::Value;
use zeroize::Zeroizing;

use super::{
    DEFAULT_PATH, INVALID_CONFIG, INVALID_JSON, SCHEMA, path, prompt, read, save, write_project,
};
use crate::{
    Args, Config, Exit, auth, bunker, manifest, resolve,
    ui::{cyan, green, header, red, yellow},
};

const RELAYS: &[&str] = &[
    "wss://nostr.cercatrova.me",
    "wss://relay.primal.net",
    "wss://relay.wellorder.net",
    "wss://nos.lol",
    "wss://nostr-pub.wellorder.net",
    "wss://relay.damus.io",
];
const SERVERS: &[&str] = &[
    "https://cdn.hzrd149.com",
    "https://cdn.sovbit.host",
    "https://cdn.nostrcheck.me",
    "https://nostr.download",
];
const CONNECT_RELAY: &str = "wss://relay.nsec.app";

/// A private key is deliberately kept separate from serializable configuration.
pub enum KeyChoice {
    Private(Zeroizing<String>),
    Existing(String),
    NewBunker,
}

enum Connection {
    Qr(Vec<String>),
    Uri(Zeroizing<String>),
}

/// The wizard can be exercised with scripted answers and an isolated signer
/// without changing process globals or consulting the user's keychain.
trait Setup {
    fn select(&mut self, message: &str, choices: &[&str]) -> Result<usize>;
    fn input(&mut self, message: &str, suggestions: &[&str]) -> Result<String>;
    fn secret(&mut self, message: &str) -> Result<Zeroizing<String>>;
    fn confirm(&mut self, message: &str, default: bool) -> Result<bool>;
    fn show_key(&mut self, key: &str) -> Result<()>;
    async fn bunkers(&self) -> Result<Vec<String>>;
    async fn connect(&self, connection: Connection) -> Result<String>;
}

struct Terminal;
impl Setup for Terminal {
    fn select(&mut self, message: &str, choices: &[&str]) -> Result<usize> {
        prompt::select(message, choices)
    }
    fn input(&mut self, message: &str, suggestions: &[&str]) -> Result<String> {
        prompt::input(message, suggestions)
    }
    fn secret(&mut self, message: &str) -> Result<Zeroizing<String>> {
        prompt::secret(message)
    }
    fn confirm(&mut self, message: &str, default: bool) -> Result<bool> {
        prompt::confirm(message, default)
    }
    fn show_key(&mut self, key: &str) -> Result<()> {
        // This is a one-time display on a terminal only. Do not send the key
        // through a logger, save it in config or print to a redirected stream.
        prompt::check_terminal()?;
        let label = green("Generated new private key: ");
        writeln!(io::stdout().lock(), "{label}{key}")?;
        Ok(())
    }
    async fn bunkers(&self) -> Result<Vec<String>> {
        prompt::check_terminal()?;
        bunker::list().await
    }
    async fn connect(&self, connection: Connection) -> Result<String> {
        pair(connection, bunker::store_as).await
    }
}

impl Connection {
    async fn signer(self) -> Result<auth::Signer> {
        match self {
            Self::Qr(relays) => auth::initiate_nostr_connect("nsyte", &relays).await,
            Self::Uri(uri) => auth::from_secret(&uri).await,
        }
    }
}

async fn pair(
    connection: Connection,
    store: impl AsyncFnOnce(&str, &str) -> Result<()>,
) -> Result<String> {
    let signer = connection.signer().await?;
    let pubkey = signer.pubkey().to_owned();
    let credential = Zeroizing::new(signer.nbunksec()?);
    store(&pubkey, &credential).await?;
    println!(
        "{}",
        green(format!(
            "Successfully connected to bunker {}...\nGenerated and stored nbunksec string.",
            &pubkey[..8]
        ))
    );
    println!("{}", cyan("Disconnecting from bunker..."));
    drop(signer);
    println!("{}", green("Disconnected from bunker."));
    Ok(pubkey)
}

/// Interactive key selection is also used for read-only identity resolution.
pub async fn choose_key() -> Result<KeyChoice> {
    select_key(&mut Terminal, "Enter your private key (nsec/hex):").await
}

async fn select_key(ui: &mut impl Setup, private_prompt: &str) -> Result<KeyChoice> {
    let bunkers = ui.bunkers().await?;
    let mut options = vec!["Generate a new private key", "Use an existing private key"];
    if bunkers.is_empty() {
        options.push("Connect to an NSEC bunker");
    } else {
        options.extend([
            "Use an existing NSEC bunker",
            "Connect to a new NSEC bunker",
        ]);
    }
    match ui.select("How would you like to manage your nostr key?", &options)? {
        0 => {
            let keys = Keys::generate();
            let private = Zeroizing::new(keys.secret_key().to_secret_hex());
            ui.show_key(&private)?;
            println!(
                "{}",
                yellow(
                    "IMPORTANT: Save this key securely. It will not be stored and cannot be recovered!"
                )
            );
            println!(
                "{}",
                green(format!(
                    "Your public key is: {}",
                    keys.public_key().to_hex()
                ))
            );
            Ok(KeyChoice::Private(private))
        }
        1 => Ok(KeyChoice::Private(ui.secret(private_prompt)?)),
        2 if !bunkers.is_empty() => {
            let labels: Vec<_> = bunkers
                .iter()
                .map(|key| {
                    let first: String = key.chars().take(8).collect();
                    let last: String = key.chars().skip(key.len().saturating_sub(4)).collect();
                    format!("{first}...{last}")
                })
                .collect();
            let names: Vec<_> = labels.iter().map(String::as_str).collect();
            let index = ui.select("Select an existing bunker:", &names)?;
            Ok(KeyChoice::Existing(bunkers[index].clone()))
        }
        _ => Ok(KeyChoice::NewBunker),
    }
}

async fn connect(ui: &mut impl Setup) -> Result<String> {
    let choice = ui.select(
        "How would you like to connect to the bunker?",
        &["Scan QR Code (Nostr Connect)", "Enter Bunker URL manually"],
    )?;
    let connection = if choice == 0 {
        let mut relays = loop {
            let input = ui.input(
                &format!(
                    "Enter relays (comma-separated), or press Enter for default ({CONNECT_RELAY}):"
                ),
                &[],
            )?;
            if input.trim().is_empty() {
                break vec![CONNECT_RELAY.to_owned()];
            }
            match resolve::parse_relays_checked(&input) {
                Ok(relays) => break relays,
                Err(error) => println!("{}", yellow(error.to_string())),
            }
        };
        if relays.is_empty() {
            println!("{}", yellow("No relays provided. Using default relays."));
            relays.push(CONNECT_RELAY.to_owned());
        }
        println!(
            "{}",
            cyan(format!(
                "Initiating Nostr Connect as 'nsyte' on relays: {}",
                relays.join(", ")
            ))
        );
        Connection::Qr(relays)
    } else {
        let url = loop {
            let url = ui.secret("Enter the bunker URL (bunker://...):")?;
            if url.trim().starts_with("bunker://") {
                break url;
            }
            println!(
                "{}",
                yellow(
                    "Bunker URL must start with bunker:// (format: bunker://<pubkey>?relay=...)"
                )
            );
        };
        println!("{}", cyan("Connecting to bunker via URL..."));
        Connection::Uri(url)
    };
    ui.connect(connection).await.map_err(|error| {
        eprintln!("{}", red(format!("Failed to connect to bunker: {error}")));
        Exit(1).into()
    })
}

fn urls(ui: &mut impl Setup, relay: bool) -> Result<Vec<String>> {
    let (label, suggestions) = if relay {
        ("Enter relay URL:", RELAYS)
    } else {
        ("Enter blossom server URL:", SERVERS)
    };
    let mut urls = Vec::new();
    loop {
        let input = ui.input(label, suggestions)?;
        if input.is_empty() {
            return Ok(urls);
        }
        if super::has_url_credentials(&input) {
            println!("{}", yellow(super::validation::CREDENTIALS_ERROR));
            continue;
        }
        if relay {
            match resolve::normalize_relay(&input) {
                Ok(url) => urls.push(url),
                Err(error) => println!("{}", yellow(error.to_string())),
            }
        } else if ["http://", "https://", "ws://", "wss://"]
            .iter()
            .any(|scheme| input.starts_with(scheme))
        {
            urls.push(input);
        } else {
            println!(
                "{}",
                yellow(
                    "Invalid URL format. Please include the protocol (http://, https://, ws://, wss://)"
                )
            );
        }
    }
}

fn site(ui: &mut impl Setup, config: &mut Config) -> Result<()> {
    let named = ui.select(
        "What type of site are you creating?",
        &[
            "Root site - e.g., npub1xxxx.nsite.lol",
            "Named site - e.g., {base36pubkey}blog.nsite.lol",
        ],
    )? == 1;
    if named {
        loop {
            let input = ui.input(
                "Enter site identifier (lowercase, max 13 chars, e.g., blog, my-site):",
                &[],
            )?;
            let id = input.trim();
            if id.is_empty() {
                println!("{}", yellow("Site identifier is required"));
            } else if let Err(error) = manifest::validate_id(id) {
                println!("{}", yellow(error.to_string()));
            } else {
                config.id = Some(id.to_owned());
                break;
            }
        }
    }
    let title = ui.input("Enter site title (optional):", &[])?;
    let description = ui.input("Enter site description (optional):", &[])?;
    config.title = (!title.is_empty()).then_some(title);
    config.description = (!description.is_empty()).then_some(description);
    println!(
        "{}",
        cyan("\nEnter nostr relay URLs (leave empty when done):")
    );
    config.relays = urls(ui, true)?;
    println!(
        "{}",
        cyan("\nEnter blossom server URLs (leave empty when done):")
    );
    config.servers = urls(ui, false)?;
    config.schema = SCHEMA["$id"].as_str().map(str::to_owned);
    Ok(())
}

type Project = (Config, Option<Zeroizing<String>>);

async fn configure(
    ui: &mut impl Setup,
    path: &Path,
    existing: Option<Config>,
    skip: bool,
) -> Result<Project> {
    let initial = existing.is_none();
    let mut config = existing.unwrap_or_default();
    if skip {
        ensure!(
            initial || config.bunker_pubkey.is_some(),
            "No key configuration found and running in non-interactive mode. Please provide key configuration via CLI arguments."
        );
        return Ok((config, None));
    }
    if config.bunker_pubkey.is_some() {
        return Ok((config, None));
    }
    if initial {
        println!(
            "{}",
            cyan("No existing project configuration found. Setting up a new one:")
        );
        println!("{}", cyan("Welcome to nsyte setup!"));
    } else {
        println!(
            "{}",
            yellow("No key configuration found. Let's set that up:")
        );
    }
    let mut secret = None;
    match select_key(ui, "Enter your nostr private key (nsec/hex):").await? {
        KeyChoice::Private(key) => secret = Some(key),
        KeyChoice::Existing(key) => {
            println!(
                "{}",
                green(format!(
                    "Using existing bunker with pubkey: {}...",
                    key.chars().take(8).collect::<String>()
                ))
            );
            config.bunker_pubkey = Some(key);
        }
        KeyChoice::NewBunker => config.bunker_pubkey = Some(connect(ui).await?),
    }
    if initial {
        site(ui, &mut config)?;
        let mut value = serde_json::to_value(&config)?;
        if config.id.is_none() {
            // Preserve the wizard's explicit null for a root site, before title and description.
            let fields = value.as_object_mut().unwrap();
            let pos = fields.len()
                - usize::from(config.title.is_some())
                - usize::from(config.description.is_some());
            fields.shift_insert(pos, "id".into(), Value::Null);
        }
        write_project(path, value, false)?;
    } else if config.bunker_pubkey.is_some() {
        save(path, &config)?;
        println!("{}", green("Key configuration set up successfully!"));
    } else {
        println!("{}", green("Key configuration completed."));
    }
    Ok((config, secret))
}

/// Set up a missing project or add a signing method to an existing one.
pub async fn setup(args: &Args) -> Result<Config> {
    let file = path(args);
    let (config, _) = configure(
        &mut Terminal,
        &file,
        read(&file)?,
        args.flag("non-interactive"),
    )
    .await?;
    Ok(config)
}

/// Deployment needs the supplied or generated key for this invocation only.
pub async fn setup_with_secret(args: &Args) -> Result<(Config, Option<String>)> {
    let file = path(args);
    let (config, secret) = configure(
        &mut Terminal,
        &file,
        read(&file)?,
        args.flag("non-interactive"),
    )
    .await?;
    Ok((config, secret.map(|mut key| std::mem::take(&mut *key))))
}

async fn initialize(ui: &mut impl Setup, file: &Path) -> Result<()> {
    let (existing, retry) = match read(file) {
        Ok(config) => (config, false),
        Err(error) if matches!(error.to_string().as_str(), INVALID_JSON | INVALID_CONFIG) => {
            if !ui.confirm("Would you like to reinitialize the configuration? This will overwrite the existing invalid config.", false)? {
                println!("{}", yellow("\nInitialization cancelled. Please fix the configuration manually or run 'nsyte init' again."));
                bail!(Exit(1));
            }
            // Defer replacement until the user finishes answering. A cancelled
            // wizard must not destroy the invalid file or a different project.
            (None, true)
        }
        Err(error) => return Err(error),
    };
    let result = configure(ui, file, existing, false).await;
    let (config, secret) = match result {
        Err(error) if retry && !error.is::<Exit>() => {
            eprintln!(
                "{}",
                red(format!("\nError reinitializing project: {error}"))
            );
            bail!(Exit(1));
        }
        other => other?,
    };
    if retry {
        println!("{}", yellow("\nRemoved invalid configuration file."));
    }
    let verb = if retry {
        "reinitialized"
    } else {
        "initialized"
    };
    let auth = if secret.is_some() {
        "private key"
    } else {
        "bunker connection"
    };
    let site = config
        .id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("root");
    let display = file.to_str().unwrap_or(DEFAULT_PATH);
    for line in [
        format!("\nProject {verb} successfully with:"),
        format!("- Site: {site}"),
        format!("- Authentication: {auth}"),
        format!("- Relays: {}", config.relays.len()),
        format!("- Blossom servers: {}", config.servers.len()),
        format!("\nConfiguration saved to {display}"),
    ] {
        println!("{}", green(line));
    }
    Ok(())
}

pub(super) async fn init(args: &Args) -> Result<()> {
    println!("{}", header());
    match initialize(&mut Terminal, &path(args)).await {
        Err(error) if !error.is::<Exit>() => {
            eprintln!("{}", red(format!("\nError initializing project: {error}")));
            bail!(Exit(1));
        }
        other => other,
    }
}

#[cfg(test)]
mod tests;
