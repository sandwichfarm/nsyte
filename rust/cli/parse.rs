use std::collections::VecDeque;
use std::process::ExitCode;

use super::{Args, Command, Handler, OptionSpec, ROOT, help, option, timestamp};
use crate::ui;

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub(super) struct Error {
    message: String,
    command: &'static Command,
    path: String,
}

impl Error {
    // Commands with a registered error callback report a single contextual
    // diagnostic instead of printing their entire help table.
    pub(super) fn report(&self) -> ExitCode {
        let (logger, context) = match self.path.as_str() {
            "nsyte deploy" => ("error-utils", "Error deploying site"),
            "nsyte list" => ("error-utils", "Error listing files"),
            "nsyte sites" => ("error-utils", "Error listing sites"),
            "nsyte snapshot" => ("error-utils", "Error creating snapshot"),
            "nsyte status" => ("error-utils", "Error checking site status"),
            "nsyte delete" => ("delete", "Error deleting"),
            "nsyte undeploy" => ("undeploy", "Error undeploying"),
            "nsyte download" => ("download", "Error downloading files"),
            "nsyte run" => ("run", "Error running resolver server"),
            "nsyte serve" => ("serve", "Error serving directory"),
            "nsyte scan" => {
                eprintln!("{}", ui::red(format!("Error scanning for secrets: {self}")));
                return ExitCode::FAILURE;
            }
            _ if self.message.starts_with("Invalid --created-at") => {
                ui::Logger::new("cli").error(format!("CLI error: {self}"));
                eprintln!("Error: {self}");
                return ExitCode::FAILURE;
            }
            _ => {
                println!("{}", help::page(self.command, &self.path));
                eprintln!("{}", ui::red(format!("  {}: {self}\n", ui::bold("error"))));
                return 2.into();
            }
        };
        let message = format!("{context}: {self}");
        ui::Logger::new(logger).error(&message);
        eprintln!("{}", ui::red(format!("Error: {message}")));
        ExitCode::FAILURE
    }
}

struct Parser {
    args: Args,
    command: &'static Command,
    path: String,
    local_options: usize,
    standalone: Option<&'static str>,
}

impl Parser {
    fn error(&self, message: String) -> Error {
        Error {
            message: ui::safe_text(ui::redact(&message)),
            command: self.command,
            path: self.path.clone(),
        }
    }

    fn positional(&mut self, value: String) -> Result<(), Error> {
        if self.command.children.is_empty() || self.args.flag("version") {
            self.args.positional.push(value);
            return Ok(());
        }
        let Some(command) = self.command.child(&value) else {
            let closest = self
                .command
                .children
                .iter()
                .map(|c| c.name)
                .min_by_key(|name| strsim::levenshtein(&value, name))
                .unwrap_or_default();
            return Err(self.error(format!(
                "Unknown command \"{value}\". Did you mean command \"{closest}\"?"
            )));
        };
        if self.args.command.is_empty() {
            self.args.command = command.name.to_owned();
            if self.local_options == 0 {
                self.args.deprecated_alias = match value.as_str() {
                    "upload" => Some("upload"),
                    "purge" => Some("purge"),
                    _ => None,
                };
            }
        } else {
            self.args.positional.push(command.name.to_owned());
        }
        self.path.push(' ');
        self.path.push_str(command.name);
        self.command = command;
        // Help follows a nested command. Other global flags were already
        // consumed by the parent command.
        self.local_options = usize::from(self.args.flag("help"));
        Ok(())
    }

    fn lookup(&self, flag: &str) -> Result<OptionSpec, Error> {
        // In particular, -c resolves to the global config path on both
        // deploy and run. Use the long options for concurrency or cache-dir.
        let spec = self.command.options().find(|o| {
            flag.strip_prefix("--") == Some(o.name)
                || o.short
                    .is_some_and(|c| flag.len() == 2 && flag.ends_with(c))
        });
        if let Some(spec) = spec {
            return Ok(*spec);
        }
        let lower = flag.to_ascii_lowercase();
        let closest = self
            .command
            .options()
            .flat_map(|o| {
                std::iter::once(format!("--{}", o.name)).chain(o.short.map(|c| format!("-{c}")))
            })
            .min_by_key(|name| strsim::levenshtein(&lower, &name.to_ascii_lowercase()))
            .unwrap_or_default();
        let reason = if flag.starts_with("---") || (flag.starts_with("--") && flag.len() < 4) {
            "Invalid"
        } else {
            "Unknown"
        };
        Err(self.error(format!(
            "{reason} option \"{flag}\". Did you mean option \"{closest}\"?"
        )))
    }

    fn option(
        &mut self,
        flag: &str,
        inline: Option<&str>,
        rest: &mut VecDeque<String>,
    ) -> Result<(), Error> {
        // The bunker guide also documents an execution-only opt-out. It was
        // handled by the connection helper but absent from Cliffy's table.
        let spec = if self.path == "nsyte bunker connect" && flag == "--no-persist" {
            option("no-persist", "Do not retain this connection")
        } else {
            self.lookup(flag)?
        };
        let name = spec.name;
        let positive = name.strip_prefix("no-").unwrap_or(name);
        if self.args.options.contains_key(positive)
            || self.args.options.contains_key(&format!("no-{positive}"))
        {
            let repeated = if name != positive && self.args.options.contains_key(positive) {
                format!("--{positive}")
            } else {
                flag.to_owned()
            };
            return Err(self.error(format!(
                "Option \"{repeated}\" can only occur once, but was found several times."
            )));
        }
        let inline = inline.filter(|s| !s.is_empty());
        let value = if spec.value.is_some() {
            let value = inline
                .map(str::to_owned)
                .or_else(|| rest.pop_front())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| self.error(format!("Missing value for option \"--{name}\".")))?;
            if name == "created-at" && timestamp::parse(&value).is_none() {
                return Err(self.error(format!("Invalid --created-at value \"{value}\". Expected Unix epoch seconds or ISO 8601 datetime.")));
            }
            if matches!(name, "relays" | "servers" | "relay")
                && value.split(',').any(crate::config::has_url_credentials)
            {
                return Err(self.error(format!(
                    "Remove credentials from URLs supplied to \"--{name}\"."
                )));
            }
            if spec.numeric {
                number(&value).ok_or_else(|| {
                    self.error(format!(
                        "Option \"--{name}\" must be of type \"number\", but got \"{value}\"."
                    ))
                })?
            } else {
                value
            }
        } else if let Some(value) = inline {
            return Err(self.error(format!(
                "Option \"--{name}\" doesn't take a value, but got \"{value}\"."
            )));
        } else {
            "true".into()
        };
        if name == "version" {
            // Version is a root-only option. Cliffy finishes parsing the
            // preceding globals before starting the root's local options.
            self.check_standalone()?;
            self.local_options = 0;
            self.args.short_version = flag == "-V";
        }
        if matches!(name, "version" | "help") {
            self.standalone = Some(name);
        }
        self.args.options.insert(name.to_owned(), value.into());
        self.local_options += 1;
        Ok(())
    }

    fn check_standalone(&self) -> Result<(), Error> {
        if let Some(name) = self.standalone
            && self.local_options > 1
        {
            // Standalone requests use exactly the options printed in help.
            // Cliffy diagnoses unregistered flags before option conflicts.
            for key in self.args.options.keys() {
                self.lookup(&format!("--{key}"))?;
            }
            return Err(self.error(format!(
                "Option \"--{name}\" cannot be combined with other options."
            )));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Args, Error> {
        self.check_standalone()?;
        if self.args.flag("help") {
            return Ok(self.args);
        }
        let skip = usize::from(self.args.command == "bunker" && self.path != "nsyte bunker");
        let supplied = &self.args.positional[skip..];
        let usage = self.command.usage;
        let names: Vec<_> = usage.split_whitespace().collect();
        let required = names.iter().take_while(|s| s.starts_with('<')).count();
        if supplied.len() < required {
            let missing = names[supplied.len()..required]
                .iter()
                .map(|s| s.trim_matches(['<', '>']))
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if supplied.is_empty() { "(s)" } else { "" };
            return Err(self.error(format!("Missing argument{suffix}: {missing}")));
        }
        if supplied.len() > names.len() && !usage.ends_with("...]") {
            if names.is_empty() && !self.args.flag("version") {
                return Err(self.error(format!(
                    "No arguments allowed for command \"{}\".",
                    self.path
                )));
            }
            return Err(self.error(format!(
                "Too many arguments: {}",
                supplied[names.len()..].join(" ")
            )));
        }
        self.args.handler = if self.args.flag("version") {
            Handler::Help
        } else {
            self.command.handler
        };
        Ok(self.args)
    }
}

/// Cliffy's number type uses JavaScript Number, accepting hexadecimal, binary,
/// octal, scientific notation and leading whitespace. Store a canonical value
/// so an option like "-p 8e3" can be validated as port 8000 by the gateway.
fn number(input: &str) -> Option<String> {
    let text = input.trim();
    let n = match text.as_bytes() {
        [] => 0.0,
        [b'0', b'x' | b'X', ..] => u64::from_str_radix(&text[2..], 16).ok()? as f64,
        [b'0', b'o' | b'O', ..] => u64::from_str_radix(&text[2..], 8).ok()? as f64,
        [b'0', b'b' | b'B', ..] => u64::from_str_radix(&text[2..], 2).ok()? as f64,
        _ => text.parse().ok()?,
    };
    n.is_finite()
        .then(|| if n == 0.0 { "0".into() } else { n.to_string() })
}

/// Short flags are expanded before values are consumed. As in Cliffy, -ivf
/// becomes three flags and -p8080 becomes a flag followed by a numeric value.
fn expand_short(word: &str, rest: &mut VecDeque<String>) -> String {
    let (letters, suffix) = word[1..].split_at(word.find('=').unwrap_or(word.len()) - 1);
    let mut flags = letters.chars();
    let first = flags.next().expect("non-empty short option");
    if word.ends_with(|c: char| c.is_ascii_digit()) {
        rest.push_front(format!("{}{suffix}", flags.as_str()));
    } else {
        let mut tail = suffix;
        for flag in flags.rev() {
            rest.push_front(format!("-{flag}{tail}"));
            tail = "";
        }
    }
    format!("-{first}")
}

pub(super) fn parse(mut rest: VecDeque<String>) -> Result<Args, Error> {
    let mut parser = Parser {
        args: Args::default(),
        command: &ROOT,
        path: ROOT.name.to_owned(),
        local_options: 0,
        standalone: None,
    };
    while let Some(word) = rest.pop_front() {
        if word == "--" {
            // Cliffy stores literal arguments separately. nsyte commands do not consume them.
            break;
        }
        if !word.starts_with('-') || word == "-" {
            parser.positional(word)?;
            continue;
        }
        let flag = word.split('=').next().unwrap();
        let word = if !flag.starts_with("--") && flag.chars().nth(2).is_some_and(|c| c != '.') {
            expand_short(&word, &mut rest)
        } else {
            word
        };
        let (flag, inline) = word
            .split_once('=')
            .map_or((word.as_str(), None), |(k, v)| (k, Some(v)));
        parser.option(flag, inline, &mut rest)?;
    }
    parser.finish()
}
