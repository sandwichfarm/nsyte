//! Bunker session management, project selection and ephemeral CI credentials.
use crate::{
    Args, auth, config, resolve,
    ui::{bold, cyan, dim, gray, green, red, yellow},
};
use anyhow::{Result, bail, ensure};
use futures_util::future::join_all;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

mod connect;
mod encrypted;
mod keychain;
mod storage;

use storage::Store;

const EMPTY: &str = "No bunkers found in system storage.";
const STORE_SECURELY: &str = "\nStore this securely. It contains sensitive key material.";
const USE_PROJECT: &str = "Would you like to use this bunker for the current project?";

/// Read a session by its exact stored account. Older clients used both the
/// user's public key and the remote signer's public key as account names.
pub async fn lookup(pubkey: &str) -> Result<Option<String>> {
    Ok(Store::open(false)
        .await?
        .get(pubkey)
        .await?
        .map(|s| s.to_string()))
}

/// Return all stored account names without exporting any credentials.
pub async fn list() -> Result<Vec<String>> {
    Store::open(false).await?.accounts().await
}

/// Import a session under its remote signer's public key.
pub async fn store(value: &str) -> Result<String> {
    let (account, _) = public_info(value)?;
    Store::open(false).await?.put(&account, value).await?;
    Ok(account)
}

/// Pairing by QR can identify a user whose key differs from the remote signer.
pub async fn store_as(pubkey: &str, value: &str) -> Result<()> {
    ensure!(is_pubkey(pubkey), "Invalid bunker pubkey");
    public_info(value)?;
    Store::open(false).await?.put(pubkey, value).await
}

fn public_info(value: &str) -> Result<(String, Vec<String>)> {
    let mut info = auth::decode_nbunksec(value)?;
    info.local_key.zeroize();
    info.secret.zeroize();
    Ok((info.pubkey, info.relays))
}

// Relay hints are untrusted input. Preserve ordinary URLs verbatim while
// keeping embedded credentials and terminal controls out of diagnostics.
fn public_text(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if ["secret=", "token=", "password="]
        .iter()
        .any(|field| lower.contains(field))
        || url::Url::parse(value).is_ok_and(|url| url.password().is_some())
    {
        return "[redacted]".into();
    }
    crate::ui::safe_text(crate::ui::redact(value))
}

fn is_pubkey(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit())
}

fn short(key: &str) -> String {
    format!("{}...", key.chars().take(8).collect::<String>())
}

async fn name(key: &str) -> String {
    if is_pubkey(key) {
        resolve::display_name_with_timeout(key, Duration::from_secs(1)).await
    } else {
        format!(
            "{}...",
            key.chars()
                .filter(|c| !c.is_control())
                .take(16)
                .collect::<String>()
        )
    }
}

async fn names(keys: &[String]) -> Vec<String> {
    join_all(keys.iter().map(|key| name(key))).await
}

trait Terminal {
    fn line(&self, text: impl AsRef<str>);
    fn select(&self, question: &str, options: &[&str]) -> Result<usize>;
    fn confirm(&self, question: &str, default: bool) -> Result<bool>;
    fn secret(&self, question: &str) -> Result<Zeroizing<String>>;
    fn input(&self, question: &str, suggestions: &[&str]) -> Result<String>;
}

struct Console;

fn confirm_on_terminal(question: &str, default: bool, interactive: bool) -> Result<bool> {
    if interactive {
        config::prompt::confirm(question, default)
    } else {
        Ok(false)
    }
}

impl Terminal for Console {
    fn line(&self, text: impl AsRef<str>) {
        println!("{}", text.as_ref());
    }
    fn select(&self, question: &str, options: &[&str]) -> Result<usize> {
        config::prompt::select(question, options)
    }
    fn confirm(&self, question: &str, default: bool) -> Result<bool> {
        // Never mutate a project or delete a credential at an unattended prompt.
        confirm_on_terminal(
            question,
            default,
            io::stdin().is_terminal() && io::stdout().is_terminal(),
        )
    }
    fn secret(&self, question: &str) -> Result<Zeroizing<String>> {
        config::prompt::secret(question)
    }
    fn input(&self, question: &str, suggestions: &[&str]) -> Result<String> {
        config::prompt::input(question, suggestions)
    }
}

/// Migration can encounter projects that predate the current config schema.
/// Extract only the local account name. An invalid file must not trigger setup
/// or a network lookup during keychain discovery.
fn migration_account(project: &Path) -> Option<String> {
    let source = std::fs::read(project).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&source).ok()?;
    value
        .get("bunkerPubkey")?
        .as_str()
        .filter(|key| is_pubkey(key))
        .map(str::to_owned)
}

/// Run bunker commands or issue an unpersisted CI session. Opening the store
/// is intentionally deferred so CI also skips any legacy-file migration.
pub async fn run(args: &Args) -> Result<()> {
    let project = config::path(args);
    if args.command == "ci" || args.pos(0) == Some("connect") {
        return connect::execute(args, &project, &Console, Store::open, connect::pair).await;
    }
    let store = Store::open(args.flag("force-encrypted-storage")).await?;
    Commands {
        store,
        project: &project,
        terminal: &Console,
    }
    .execute(args)
    .await
}

struct Commands<'a, T> {
    store: Store,
    project: &'a Path,
    terminal: &'a T,
}

impl<T: Terminal> Commands<'_, T> {
    async fn execute(&self, args: &Args) -> Result<()> {
        match args.pos(0) {
            Some("list") => self.list().await,
            Some("import") => self.import(args.pos(1)).await.map_err(|error| {
                if error.is::<crate::Exit>() {
                    error
                } else {
                    anyhow::anyhow!("Failed to import nbunksec: {error}")
                }
            }),
            Some("migrate") => self.migrate(&args.positional[1..]).await,
            Some(action @ ("export" | "use" | "remove")) => {
                let Some(account) = self.choose(action, args.pos(1)).await? else {
                    return Ok(());
                };
                if action == "remove" {
                    return self.remove(&account, auth::logout).await;
                }
                let Some(value) = self.store.get(&account).await? else {
                    self.terminal.line(red(format!(
                        "No bunker found with pubkey {}",
                        short(&account)
                    )));
                    return Ok(());
                };
                if action == "export" {
                    self.terminal
                        .line(cyan("\nNbunk string for selected bunker:"));
                    self.terminal.line(value.as_str());
                    self.terminal.line(yellow(STORE_SECURELY));
                    return Ok(());
                }
                self.use_project(&account).await
            }
            _ => bail!("Unknown bunker command"),
        }
    }

    async fn list(&self) -> Result<()> {
        let out = self.terminal;
        let keys = self.store.accounts().await?;
        if keys.is_empty() {
            out.line(yellow(EMPTY));
            return Ok(());
        }
        let labels = names(&keys).await;
        out.line(cyan("\nStored Bunkers:"));
        for (key, label) in keys.iter().zip(&labels) {
            let info = match self.store.get(key).await {
                Ok(None) => continue,
                Ok(Some(value)) => public_info(&value),
                Err(err) => Err(err),
            };
            match info {
                Ok((_, relays)) => {
                    self.show_account(key, label);
                    let hints = relays.iter().map(|r| public_text(r)).collect::<Vec<_>>();
                    out.line(format!("  Relays: {}", hints.join(", ")));
                }
                Err(_) => out.line(format!(
                    "- {} {}",
                    yellow(label),
                    dim("(Corrupted or invalid nbunksec)")
                )),
            }
        }
        match config::read(self.project).map(|config| config.and_then(|c| c.bunker_pubkey)) {
            Ok(Some(key)) => {
                out.line(cyan("\nCurrent project uses bunker:"));
                let label = keys
                    .iter()
                    .position(|k| k == &key)
                    .map(|i| &labels[i])
                    .unwrap_or(&key);
                self.show_account(&key, label);
            }
            Ok(None) => out.line(yellow(
                "\nCurrent project is not configured to use any bunker.",
            )),
            Err(_) => out.line(yellow(
                "\nCurrent project configuration could not be read (may be invalid).",
            )),
        }
        Ok(())
    }

    fn show_account(&self, account: &str, label: &str) {
        self.terminal.line(format!("- {}", green(label)));
        if label != account && is_pubkey(account) {
            self.terminal.line(format!(
                "  {}",
                gray(format!("Pubkey: {}...{}", &account[..16], &account[56..]))
            ));
        }
    }

    async fn import(&self, arg: Option<&str>) -> Result<()> {
        let value = match arg.filter(|s| !s.is_empty()) {
            Some(value) => Zeroizing::new(value.to_owned()),
            None => loop {
                let value = self
                    .terminal
                    .secret("Enter the nbunksec string to import:")?;
                if value.trim().is_empty() {
                    self.terminal.line(yellow("Import cancelled."));
                    return Ok(());
                }
                if value.trim().starts_with("nbunksec") {
                    break value;
                }
                self.terminal
                    .line(red("Invalid nbunksec string. Must start with 'nbunksec'"));
            },
        };
        let value = value.trim();
        let (account, _) = public_info(value)?;
        self.store.put(&account, value).await?;
        self.terminal.line(green(format!(
            "Successfully imported bunker with pubkey {}",
            short(&account)
        )));
        self.offer_project(&account).await
    }

    async fn offer_project(&self, account: &str) -> Result<()> {
        if self.terminal.confirm(USE_PROJECT, true)? {
            self.use_project(account).await?;
        }
        Ok(())
    }

    async fn use_project(&self, account: &str) -> Result<()> {
        let Some(mut config) = config::read(self.project)? else {
            self.terminal.line(red(
                "No project configuration found. Initialize a project first with 'nsyte init'.",
            ));
            return Ok(());
        };
        config.bunker_pubkey = Some(account.to_owned());
        config::save(self.project, &config)?;
        self.terminal.line(green(format!(
            "Project configured to use bunker: {}",
            name(account).await
        )));
        Ok(())
    }

    async fn resolve_account(&self, input: &str) -> Result<String> {
        let pubkey = resolve::identifier(input).await?;
        let accounts = self.store.accounts().await?;
        if accounts.contains(&pubkey) {
            return Ok(pubkey);
        }
        // Older QR pairings saved the session under the user key. Accept the
        // remote public key too, even when other entries cannot be decrypted.
        for key in accounts {
            if let Ok(Some(value)) = self.store.get(&key).await
                && let Ok((remote, _)) = public_info(&value)
                && remote == pubkey
            {
                return Ok(key);
            }
        }
        Ok(pubkey)
    }

    async fn choose(&self, action: &str, arg: Option<&str>) -> Result<Option<String>> {
        if let Some(input) = arg.filter(|s| !s.is_empty()) {
            return Ok(Some(self.resolve_account(input).await?));
        }
        let keys = self.store.accounts().await?;
        if keys.is_empty() {
            self.terminal.line(yellow(EMPTY));
            return Ok(None);
        }
        let labels = names(&keys).await;
        let options: Vec<_> = labels.iter().map(String::as_str).collect();
        let message = match action {
            "export" => "Select a bunker to export:",
            "use" => "Select a bunker to use for this project:",
            _ => "Select a bunker to remove:",
        };
        let index = self.terminal.select(message, &options)?;
        Ok(keys.get(index).cloned())
    }

    async fn remove(&self, account: &str, logout: impl AsyncFnOnce(&str) -> bool) -> Result<()> {
        let out = self.terminal;
        let label = name(account).await;
        if !out.confirm(
            &format!("Are you sure you want to remove bunker: {label}?"),
            false,
        )? {
            out.line(yellow("Operation cancelled."));
            return Ok(());
        }
        if let Some(value) = self.store.get(account).await? {
            out.line(dim("Notifying bunker that this session is ending..."));
            logout(&value).await;
        }
        if !self.store.delete(account).await? {
            out.line(yellow(format!(
                "No bunker found with pubkey {}",
                short(account)
            )));
            return Ok(());
        }
        out.line(green(format!(
            "Bunker {label} removed from system storage."
        )));
        if let Some(mut config) = config::read(self.project)?
            && config.bunker_pubkey.as_deref() == Some(account)
            && out.confirm(
                "This bunker is used by the current project. Remove it from project configuration?",
                true,
            )?
        {
            config.bunker_pubkey = None;
            config::save(self.project, &config)?;
            out.line(green("Bunker removed from project configuration."));
        }
        Ok(())
    }

    async fn migrate(&self, inputs: &[String]) -> Result<()> {
        let out = self.terminal;
        let mut keys = Vec::new();
        for input in inputs {
            keys.push(resolve::identifier(input).await?);
        }
        out.line(cyan("Bunker Migration"));
        out.line("\nRebuilding index for bunkers stored in your keychain...\n");
        if keys.is_empty() {
            out.line("Discovering all nsyte bunkers in keychain...");
            out.line(dim("Scanning project configs for bunker pubkeys..."));
            if let Some(account) = migration_account(self.project) {
                out.line(dim("Testing 1 pubkey(s) from configs..."));
                if let Ok(Some(_)) = self.store.get(&account).await {
                    keys.push(account);
                }
            }
            if keys.is_empty() {
                out.line(yellow("No nsyte bunkers found in keychain."));
                out.line("\nIf you have bunkers but they're not being found, you can specify them manually:");
                out.line(dim("  nsyte bunker migrate <pubkey1> [pubkey2] ..."));
                return Ok(());
            }
            out.line(green(format!("Found {} bunker(s) in keychain", keys.len())));
        } else {
            out.line(cyan(format!(
                "Migrating {} specified pubkey(s)...",
                keys.len()
            )));
        }
        out.line(cyan("Migrating bunkers to indexed storage...\n"));
        out.line("Checking keychain for bunkers (you may be prompted for your password)...");
        let mut found = Vec::new();
        for key in &keys {
            match self.store.get(key).await {
                Ok(Some(_)) => {
                    found.push(key);
                    out.line(dim(format!("  Found {}", short(key))));
                }
                Ok(None) => out.line(yellow(format!("  Not found: {}", short(key)))),
                Err(err) => out.line(red(format!(
                    "  Error checking {}: {}",
                    short(key),
                    public_text(&err.to_string())
                ))),
            }
        }
        if found.is_empty() {
            out.line(yellow("\nNo bunkers found in keychain."));
            return Ok(());
        }
        let missing = keys.len() - found.len();
        out.line(format!("\nMigrating {} bunkers to index...", found.len()));
        let mut migrated = 0;
        for key in found {
            match self.store.index(key).await {
                Ok(()) => {
                    out.line(green(format!("✓ Indexed {}", short(key))));
                    migrated += 1;
                }
                Err(err) => out.line(red(format!(
                    "✗ Error indexing {}: {}",
                    short(key),
                    public_text(&err.to_string())
                ))),
            }
        }
        out.line(cyan("\nMigration complete:"));
        out.line(format!("  {} bunkers indexed", green(migrated.to_string())));
        if missing > 0 {
            out.line(format!(
                "  {} pubkeys not found in keychain",
                yellow(missing.to_string())
            ));
        }
        if migrated > 0 {
            if let Err(err) = self.store.mark_migrated().await {
                crate::ui::Logger::new("bunker")
                    .warn(format!("Failed to create migration marker: {err}"));
            }
            out.line(green("\n✓ Your bunkers are now indexed for faster access"));
            out.line("Run 'nsyte bunker list' to see all bunkers");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
