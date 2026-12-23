use std::io::{self, IsTerminal, Write};

use anyhow::{Result, bail};
use zeroize::Zeroizing;

use super::{INVALID_SECRET, Signer, detect_secret, from_secret};
use crate::{Args, Config, Exit, ui};

pub(crate) fn read(message: &str, hidden: bool) -> Result<String> {
    if io::stdin().is_terminal() {
        if hidden {
            let mut secret = crate::config::prompt::secret(message)?;
            return Ok(std::mem::take(&mut *secret));
        }
        let confirmed = crate::config::prompt::confirm(message, false)?;
        return Ok(if confirmed { "y" } else { "n" }.into());
    }
    read_pipe(message, &mut io::stdin().lock(), &mut io::stderr().lock())
}

pub(super) fn read_pipe(
    message: &str,
    input: &mut dyn io::BufRead,
    output: &mut dyn Write,
) -> Result<String> {
    write!(output, "{message} ")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line)
}

fn short_key(value: &str) -> String {
    let first = value.chars().take(8).collect::<String>();
    let last = value
        .chars()
        .skip(value.chars().count().saturating_sub(4))
        .collect::<String>();
    format!("{first}...{last}")
}

pub(crate) async fn resolve(
    args: &Args,
    config: &Config,
    ask: &mut (dyn FnMut(&str, bool) -> Result<String> + Send),
) -> Result<Option<(String, Option<Signer>)>> {
    if let Some(value) = args.get("sec")
        && !value.is_empty()
    {
        if args.flag("prompt-sec") {
            ui::Logger::new("prompt-secret")
                .debug("Ignoring --prompt-sec because --sec was provided explicitly.");
        }
        return Ok(Some((value.to_owned(), None)));
    }
    if !args.flag("prompt-sec") {
        return Ok(None);
    }
    for _ in 0..3 {
        let line = Zeroizing::new(ask("Enter your nsec or nbunksec:", true)?);
        let value = line.trim();
        if detect_secret(value).is_none() {
            eprintln!("{}", ui::red(INVALID_SECRET));
            continue;
        }
        let mut checked = None;
        if let Some(expected) = config.bunker_pubkey.as_deref()
            && !expected.is_empty()
        {
            // Derivation is best effort. A connection error belongs to the command
            // that needs a signer, and should not block an unsigned preview.
            checked = from_secret(value).await.ok();
            if let Some(signer) = &checked
                && signer.pubkey() != expected
            {
                eprintln!(
                    "{}",
                    ui::yellow(format!(
                        "\n⚠️  The entered key belongs to {}, but this project is configured for {}.",
                        short_key(signer.pubkey()),
                        short_key(expected)
                    ))
                );
                eprintln!("{}", ui::yellow("This might be the wrong key.\n"));
                let answer = ask("Continue anyway?", false)?;
                if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                    eprintln!("{}", ui::red("Aborted."));
                    bail!(Exit(1));
                }
            }
        }
        return Ok(Some((value.to_owned(), checked)));
    }
    bail!("Failed to read a valid secret after 3 attempts.")
}
