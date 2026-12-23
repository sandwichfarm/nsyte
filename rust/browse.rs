//! Interactive file browser for published root and named sites.
use std::{
    io::{self, IsTerminal},
    path::Path,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use crossterm::{event::EventStream, terminal};
use futures_util::{StreamExt, stream::FuturesUnordered};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, MissedTickBehavior},
};

use crate::{Args, Exit, auth, bunker, config, files::IgnoreRules, listing, resolve, ui};
use loader::{Checks, Site};
use menu::Identity;
use screen::{Size, Terminal};
use state::{Action, Mode, State};

mod delete;
mod loader;
mod menu;
mod screen;
mod state;
#[cfg(test)]
mod tests;

/// Open the alternate screen only after resolving CLI credentials and prompts.
pub async fn run(args: &Args) -> Result<()> {
    let result = launch(args).await;
    match result {
        Ok(Some(message)) => println!("{}", ui::yellow(message)),
        Ok(None) => {}
        Err(error) if error.is::<Exit>() => return Err(error),
        Err(error) => {
            let message = format!("Error in browse mode: {error:#}");
            ui::Logger::new("error-utils").error(&message);
            return Err(anyhow!(message));
        }
    }
    Ok(())
}

async fn launch(args: &Args) -> Result<Option<String>> {
    let config = config::load(args)?;
    let identity = Identity::initial(args, &config).await?;
    let relays = if identity.is_some() {
        let relays = listing::initial_relays(args, &config)?;
        if relays.is_empty() {
            println!(
                "{}",
                ui::red("✗ No relays configured and fallbacks disabled.")
            );
            return Err(Exit(1).into());
        }
        relays
    } else {
        Vec::new()
    };
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "An interactive terminal is required."
    );
    let _guard = ui::TerminalGuard::enter()?;
    let (cols, rows) = terminal::size()?;
    let mut keys = EventStream::new();
    let mut output = io::stdout();
    let mut terminal = Terminal::new(Size::new(cols, rows), &mut keys, &mut output);
    session(&mut terminal, identity, relays, bunker::list).await
}

async fn session(
    terminal: &mut Terminal<'_>,
    mut initial: Option<Identity>,
    mut relays: Vec<String>,
    accounts: impl AsyncFn() -> Result<Vec<String>>,
) -> Result<Option<String>> {
    let mut previous: Option<String> = None;
    loop {
        let identity = if let Some(identity) = initial.take() {
            identity
        } else {
            let keys = accounts().await?;
            let Some(chosen) = menu::identity(terminal, &keys, previous.as_deref()).await? else {
                return Ok(Some(
                    "Please use 'nsyte bunker connect' to add a new bunker".into(),
                ));
            };
            relays = resolve::discovery_relays();
            chosen
        };
        terminal.loading("Initializing...", "")?;
        terminal.loading("Loading configuration...", "")?;
        let rules = IgnoreRules::read(Path::new("."));
        let sites = loader::sites(terminal, &mut relays, &identity.key).await?;
        if sites.is_empty() {
            return Ok(Some("No sites found for this user.".into()));
        }
        loop {
            let site = menu::site(terminal, &sites).await?;
            let files = loader::files(terminal, &relays, &identity.key, site, &rules).await?;
            if files.is_empty() {
                return Ok(Some(format!("No files found in {}.", site.title)));
            }
            let mut state = State::new(
                files,
                resolve::npub(&identity.key)?,
                site.title.clone(),
                sites.len() > 1,
            );
            terminal.loading(
                "Building file tree...",
                &format!(
                    "{} relays • {} servers",
                    state.relays.len(),
                    state.servers.len()
                ),
            )?;
            match view(terminal, &mut state, &identity, &relays, site).await? {
                ViewExit::Identity => break,
                ViewExit::Back if state.multiple_sites => continue,
                ViewExit::Back => return Ok(None),
            }
        }
        previous = Some(identity.key);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ViewExit {
    Identity,
    Back,
}

async fn view(
    terminal: &mut Terminal<'_>,
    state: &mut State,
    identity: &Identity,
    relays: &[String],
    site: &Site,
) -> Result<ViewExit> {
    let (tx, mut probes) = mpsc::channel(16);
    let check = Checks::new(state, terminal.size).run(relays, &identity.key, &site.servers, tx);
    tokio::pin!(check);
    let mut checking = true;
    let (progress, mut messages) = watch::channel(String::new());
    let mut deletions = FuturesUnordered::new();
    let mut prompted = None;
    let mut reset = None;
    let mut render_tick = tokio::time::interval(Duration::from_millis(100));
    render_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut dirty = false;
    terminal.draw(screen::browser(state, terminal.size))?;
    loop {
        tokio::select! {
            key = terminal.next() => {
                let action = key?.map_or(Action::Render, |key| state.key(key, terminal.size));
                match action {
                    Action::Back if deletions.is_empty() => return Ok(ViewExit::Back),
                    Action::Identity if deletions.is_empty() => return Ok(ViewExit::Identity),
                    Action::Authenticate(value) => {
                        let input = terminal.wait("Authenticating...", "", auth::from_secret(&value)).await?;
                        if let Ok(signer) = input && signer.pubkey() == identity.key {
                            prompted = Some(signer);
                            state.mode = Mode::Confirm(String::new());
                            state.status = ui::gray("Ready");
                        } else {
                            state.status = ui::red("Authentication failed: check the key and site owner.");
                        }
                    }
                    Action::Delete => {
                        reset = None;
                        let signer = match prompted.take() {
                            Some(signer) => Some(signer),
                            None => terminal.wait("Authenticating...", "", identity.signer()).await?.ok().flatten(),
                        };
                        if let Some(signer) = signer.filter(|signer| signer.pubkey() == identity.key) {
                            let targets = state.targets().into_iter().cloned().collect::<Vec<_>>();
                            state.deleting = targets.iter().map(|f| f.path.clone()).collect();
                            let count = targets.len();
                            state.status = ui::yellow(format!("Deleting {count} file{}...", if count > 1 {"s"} else {""}));
                            deletions.push(delete::execute(targets, signer, progress.clone()));
                        } else {
                            state.status = ui::yellow("Authentication required for deletion");
                            state.mode = Mode::AuthMenu;
                        }
                    }
                    _ => {}
                }
                if !matches!(state.mode, Mode::Confirm(_)) {
                    prompted = None;
                }
                terminal.draw(screen::browser(state, terminal.size))?;
                dirty = false;
            }
            _ = &mut check, if checking => checking = false,
            Some(probe) = probes.recv() => {
                // Late availability checks must not overwrite deletion results.
                probe.apply(state, reset.is_none());
                dirty = true;
            }
            Ok(()) = messages.changed(), if !deletions.is_empty() => {
                state.status = messages.borrow_and_update().clone();
                dirty = true;
            }
            Some(result) = deletions.next(), if !deletions.is_empty() => {
                let delay = match result {
                    Ok(report) => report.apply(state),
                    Err(error) => {
                        state.deleting.clear();
                        state.status = ui::red(format!("Delete failed: {}", screen::clean(&error.to_string())));
                        Duration::from_secs(5)
                    }
                };
                reset = Some(Instant::now() + delay);
                dirty = true;
            }
            _ = render_tick.tick(), if dirty || reset.is_some() => {
                if reset.is_some_and(|time| Instant::now() >= time) {
                    reset = None;
                    state.status = ui::gray("Ready");
                    dirty = true;
                }
                if dirty {
                    terminal.draw(screen::browser(state, terminal.size))?;
                    dirty = false;
                }
            }
        }
    }
}
