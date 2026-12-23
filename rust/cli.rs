//! nsyte's command grammar and process entry point. Global options are
//! inherited before command options, matching Cliffy's argument resolution.
mod commands;
mod help;
mod parse;
mod timestamp;

use std::collections::BTreeMap;
use std::fmt;
use std::process::ExitCode;

use anyhow::Result;
use zeroize::{Zeroize, Zeroizing};

use crate::{Exit, ui};
use commands::{GLOBALS, ROOT};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Each entry in the command table binds to one application handler. Both the
/// root and the bunker group show their help page when called on their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Handler {
    #[default]
    Help,
    Config,
    Deploy,
    Listing,
    Status,
    Snapshot,
    Browse,
    Transfer,
    Bunker,
    Gateway,
    Remove,
    Announce,
    Scan,
}

#[derive(Clone, Copy, Debug)]
struct Command {
    name: &'static str,
    handler: Handler,
    aliases: &'static [&'static str],
    description: &'static str,
    usage: &'static str,
    options: &'static [OptionSpec],
    children: &'static [Command],
}

impl Command {
    fn options(&self) -> impl Iterator<Item = &'static OptionSpec> {
        let globals = if self.name == "nsyte" {
            &[][..]
        } else {
            GLOBALS
        };
        globals.iter().chain(self.options)
    }

    fn child(&self, name: &str) -> Option<&'static Self> {
        self.children
            .iter()
            .find(|c| c.name == name || c.aliases.contains(&name))
    }
}

#[derive(Clone, Copy, Debug)]
struct OptionSpec {
    name: &'static str,
    short: Option<char>,
    value: Option<&'static str>,
    numeric: bool,
    description: &'static str,
    default: Option<&'static str>,
}

const fn option(name: &'static str, description: &'static str) -> OptionSpec {
    OptionSpec {
        name,
        description,
        short: None,
        value: None,
        numeric: false,
        default: None,
    }
}

impl OptionSpec {
    const fn short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }
    const fn value(mut self, value: &'static str) -> Self {
        self.value = Some(value);
        self
    }
    const fn number(mut self, value: &'static str) -> Self {
        self.numeric = true;
        self.value(value)
    }
    const fn default(mut self, default: &'static str) -> Self {
        self.default = Some(default);
        self
    }
}

/// Parsed, canonical command arguments. Keep values out of Debug output:
/// options and positional arguments can both contain credentials.
#[derive(Clone, Default)]
pub struct Args {
    pub command: String,
    pub positional: Vec<String>,
    handler: Handler,
    options: BTreeMap<String, Zeroizing<String>>,
    short_version: bool,
    deprecated_alias: Option<&'static str>,
}

impl Drop for Args {
    fn drop(&mut self) {
        // bunker import, bunker connect and ci accept secrets positionally.
        self.positional.zeroize();
    }
}

impl fmt::Debug for Args {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Args")
            .field("command", &self.command)
            .field("options", &self.options.keys())
            .finish_non_exhaustive()
    }
}

impl Args {
    /// Parse arguments after the executable name.
    pub fn parse_from(args: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Self> {
        Ok(parse::parse(
            args.into_iter().map(|s| s.as_ref().to_owned()).collect(),
        )?)
    }

    /// Access a value by its long, hyphenated name, without leading dashes.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(|s| s.as_str())
    }

    pub fn flag(&self, key: &str) -> bool {
        self.get(key) == Some("true")
    }

    pub fn pos(&self, index: usize) -> Option<&str> {
        self.positional.get(index).map(String::as_str)
    }

    /// Convert a numeric option to a count. Cliffy accepts floating-point
    /// input and the upload scheduler rounds down, with at least one worker.
    pub fn number(&self, key: &str, fallback: usize) -> usize {
        self.get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v as usize)
            .unwrap_or(fallback)
    }

    /// Honor explicit event times including epoch zero. Authorization events
    /// use the current time independently, to keep expiration windows valid.
    pub fn timestamp(&self) -> u64 {
        self.get("created-at")
            .and_then(timestamp::parse)
            .unwrap_or_else(crate::now)
    }

    /// Return a copy with one option supplied by another command or prompt.
    pub fn with(&self, key: &str, value: impl AsRef<str>) -> Self {
        let mut args = self.clone();
        args.options
            .insert(key.into(), Zeroizing::new(value.as_ref().to_owned()));
        args
    }
}

fn usage(args: &Args) -> String {
    if args.short_version {
        VERSION.to_owned()
    } else if args.flag("version") && !args.flag("help") {
        format!("nsyte {VERSION}")
    } else {
        help::render(args)
    }
}

async fn dispatch(args: &Args) -> Result<()> {
    if let Some(alias) = args.deprecated_alias
        && args.handler != Handler::Help
    {
        println!(
            "{}",
            ui::yellow(format!(
                "⚠️  The '{alias}' command is deprecated. Please use '{}' instead.\n",
                args.command
            ))
        );
    }
    // Publishing and reading commands validate the override after resolving
    // their project and identity. The gateway and removal share a resolver
    // with an infallible fallback, so validate before choosing any targets.
    if let Some(relays) = args.get("relays")
        && matches!(args.handler, Handler::Gateway | Handler::Remove)
    {
        crate::resolve::validate_relay_input(relays)?;
    }
    match args.handler {
        Handler::Help => {
            println!("{}", usage(args));
            Ok(())
        }
        Handler::Config => crate::config::run(args).await,
        Handler::Deploy => crate::deploy::run(args).await,
        Handler::Listing => crate::listing::run(args).await,
        Handler::Status => crate::status::run(args).await,
        Handler::Snapshot => crate::manifest::run(args).await,
        Handler::Browse => crate::browse::run(args).await,
        Handler::Transfer => crate::transfer::run(args).await,
        Handler::Bunker => crate::bunker::run(args).await,
        Handler::Gateway => crate::gateway::run(args).await,
        Handler::Remove => crate::remove::run(args).await,
        Handler::Announce => crate::metadata::run(args).await,
        Handler::Scan => crate::scan::run(args).await,
    }
}

/// Cleanup is best effort. A read-only working tree must still allow inspection.
fn report_cleanup(result: Result<bool>) {
    if let Err(e) = result {
        ui::Logger::new("cli").debug(format!("Config cleanup check failed: {e}"));
    }
}

/// Run the CLI. Keep connection cleanup outside command-specific error handling.
pub async fn run(argv: impl IntoIterator<Item = String>) -> ExitCode {
    #[cfg(windows)]
    ui::init_ansi();
    let args = match parse::parse(argv.into_iter().collect()) {
        Ok(args) => args,
        Err(error) => return error.report(),
    };
    ui::configure(&args);
    // A get to stdout must be a byte-for-byte copy, even when the working
    // directory has obsolete configuration files to report.
    if (args.command != "get" || args.get("output").is_some())
        && let Ok(cwd) = std::env::current_dir()
    {
        report_cleanup(crate::config::cleanup(&cwd.join(".nsite")));
    }
    let result = dispatch(&args).await;
    crate::relay::close().await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if let Some(exit) = error.downcast_ref::<Exit>() {
                return exit.0.into();
            }
            eprintln!(
                "{}",
                ui::red(format!("Error: {}", ui::redact(&error.to_string())))
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
