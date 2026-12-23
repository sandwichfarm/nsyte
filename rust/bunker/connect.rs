//! URL and QR pairing share the same session lifetime. A CI request must never
//! open the credential store, including after a failed or incomplete URL.
use super::{
    Args, Commands, Path, Result, STORE_SECURELY, Store, Terminal, Zeroizing, auth, bold, cyan,
    green, public_text, red, resolve, short, yellow,
};
use anyhow::Context;
use url::form_urlencoded::Serializer;

const DEFAULT_RELAY: &str = "wss://relay.nsec.app";
const QUOTED_URL: &str =
    "nsyte bunker connect 'bunker://pubkey?relay=wss://relay.example&secret=xxx'";

pub(super) enum Source {
    Url(Zeroizing<String>),
    Qr(Vec<String>),
}

pub(super) struct Pairing {
    account: String,
    value: Zeroizing<String>,
    signer: auth::Signer,
}

pub(super) async fn pair(source: Source) -> Result<Pairing> {
    pair_with(source, auth::initiate_nostr_connect).await
}

async fn pair_with(
    source: Source,
    initiate: impl AsyncFnOnce(&str, &[String]) -> Result<auth::Signer>,
) -> Result<Pairing> {
    let (signer, account) = match source {
        Source::Url(url) => {
            // Validate the scheme before dispatching to the general signer.
            // A pasted nbunksec must not trigger the import path in CI.
            anyhow::ensure!(
                url.starts_with("bunker://"),
                "Invalid bunker URL format. Must start with bunker://"
            );
            let signer = auth::from_secret(&url).await?;
            let remote = signer
                .remote()
                .context("Failed to establish a signer connection.")?;
            (signer, remote)
        }
        Source::Qr(relays) => {
            let signer = initiate("nsyte", &relays).await?;
            let account = signer.pubkey().to_owned();
            (signer, account)
        }
    };
    Ok(Pairing {
        account,
        value: Zeroizing::new(signer.nbunksec()?),
        signer,
    })
}

fn url_from_args(args: &Args) -> Result<Option<Zeroizing<String>>> {
    if args.command == "ci" {
        return Ok(args.pos(0).map(|s| Zeroizing::new(s.to_owned())));
    }
    if let (Some(key), Some(relays)) = (args.get("pubkey"), args.get("relay")) {
        let mut query = Serializer::new(String::new());
        let relays = resolve::parse_relays_checked(relays)
            .map_err(|error| anyhow::anyhow!(public_text(&error.to_string())))?;
        for relay in relays {
            query.append_pair("relay", &relay);
        }
        if let Some(secret) = args.get("secret").filter(|s| !s.is_empty()) {
            query.append_pair("secret", secret);
        }
        let query = Zeroizing::new(query.finish());
        return Ok(Some(Zeroizing::new(format!(
            "bunker://{key}?{}",
            query.as_str()
        ))));
    }
    Ok(args.pos(1).map(|s| Zeroizing::new(s.to_owned())))
}

fn qr_relays(out: &impl Terminal) -> Result<Source> {
    let message =
        format!("Enter relays (comma-separated), or press Enter for default ({DEFAULT_RELAY}):");
    let relays = loop {
        let input = out.input(&message, &[DEFAULT_RELAY])?;
        if input.trim().is_empty() || input.trim() == DEFAULT_RELAY {
            break vec![DEFAULT_RELAY.to_owned()];
        }
        match resolve::parse_relays_checked(&input) {
            Ok(relays) if relays.is_empty() => {
                out.line(yellow("No relays provided. Using default relays."));
                break vec![DEFAULT_RELAY.to_owned()];
            }
            Ok(relays) => break relays,
            Err(error) => out.line(red(public_text(&error.to_string()))),
        }
    };
    out.line(cyan(format!(
        "Initiating Nostr Connect as 'nsyte' on relays: {}",
        relays
            .iter()
            .map(|r| public_text(r))
            .collect::<Vec<_>>()
            .join(", ")
    )));
    Ok(Source::Qr(relays))
}

fn source(initial: Option<Zeroizing<String>>, out: &impl Terminal) -> Result<Option<Source>> {
    let mut supplied = initial;
    loop {
        let url = if let Some(value) = supplied.take().filter(|s| !s.is_empty()) {
            value
        } else {
            let choice = out.select(
                "How would you like to connect to the bunker?",
                &["Scan QR Code (Nostr Connect)", "Enter Bunker URL manually"],
            )?;
            if choice == 0 {
                return Ok(Some(qr_relays(out)?));
            }
            loop {
                let value = out.secret("Enter the bunker URL (bunker://...):")?;
                if value.trim().starts_with("bunker://") {
                    break Zeroizing::new(value.trim().to_owned());
                }
                out.line(red(
                    "Bunker URL must start with bunker:// (format: bunker://<pubkey>?relay=...)",
                ));
            }
        };
        if url.contains("?relay=") || url.contains("&relay=") || url.contains("&secret=") {
            out.line(cyan("Connecting to bunker via URL..."));
            return Ok(Some(Source::Url(url)));
        }
        out.line(yellow("The bunker URL appears to be incomplete. Shell metacharacters like ? and & need to be quoted."));
        out.line(yellow(format!("Example: {QUOTED_URL}")));
        out.line(yellow(
            "You can also enter the URL interactively to avoid shell escaping issues.\n",
        ));
        if !out.confirm(
            "Would you like to enter the bunker URL again interactively?",
            true,
        )? {
            return Ok(None);
        }
    }
}

async fn finish(
    args: &Args,
    project: &Path,
    out: &impl Terminal,
    session: &Pairing,
    open: impl AsyncFnOnce(bool) -> Result<Store>,
) -> Result<()> {
    let message = format!(
        "Successfully connected to bunker {}",
        short(&session.account)
    );
    if args.command == "ci" || args.flag("no-persist") {
        out.line(green(message));
        out.line(yellow(
            "\n⚠️  --no-persist flag used. The nbunksec will NOT be stored.\n",
        ));
        out.line(cyan(
            "Your nbunksec string (copy it now, it won't be shown again):",
        ));
        out.line(Zeroizing::new(bold(session.value.as_str())).as_str());
        out.line(yellow(STORE_SECURELY));
        return Ok(());
    }

    let store = open(args.flag("force-encrypted-storage")).await?;
    store
        .put(&session.account, &session.value)
        .await
        .context("Failed to store nbunksec")?;
    out.line(green(format!(
        "{message}\nGenerated and stored nbunksec string."
    )));
    Commands {
        store,
        project,
        terminal: out,
    }
    .offer_project(&session.account)
    .await
}

pub(super) async fn execute(
    args: &Args,
    project: &Path,
    out: &impl Terminal,
    open: impl AsyncFnOnce(bool) -> Result<Store>,
    pair: impl AsyncFnOnce(Source) -> Result<Pairing>,
) -> Result<()> {
    let ci = args.command == "ci";
    if ci {
        out.line(cyan("\nConnecting to bunker for CI/CD use..."));
        out.line(yellow(
            "This will generate an nbunksec that is never stored to disk.\n",
        ));
    }
    let initial = url_from_args(args)?;
    let result = async {
        if let Some(source) = source(initial, out)? {
            let session = pair(source).await?;
            let result = finish(args, project, out, &session, open).await;
            out.line(cyan("Disconnecting from bunker..."));
            drop(session.signer);
            out.line(green("Disconnected from bunker."));
            result?;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        if error.is::<crate::Exit>() {
            return Err(error);
        }
        let message = public_text(&error.to_string());
        out.line(red(format!("Failed to connect to bunker: {message}")));
        if message.contains("URL format") || message.contains("invalid URL") {
            out.line(yellow(
                "\nRemember to properly quote URLs with special characters in the shell:",
            ));
            out.line(cyan(format!("  {QUOTED_URL}")));
        }
    }
    if ci {
        out.line(cyan("\nUsage in CI/CD:"));
        out.line("  nsyte upload ./dist --sec ${NBUNK_SECRET}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
