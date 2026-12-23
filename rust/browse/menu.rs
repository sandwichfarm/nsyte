//! Identity selection and the root/named site menus.
use anyhow::{Context, Result, bail};
use crossterm::event::KeyCode;
use nostr::{
    Keys, PublicKey,
    nips::nip19::{FromBech32, ToBech32},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    loader::Site,
    screen::{Frame, Size, TITLE, Terminal},
};
use crate::{
    Args, Config, Exit,
    auth::{self, Signer},
    bunker, resolve, ui,
};

pub(super) enum Credential {
    Ready(Signer),
    Stored,
    Supplied(Zeroizing<String>),
    Prompt,
}

pub(super) struct Identity {
    pub key: String,
    pub credential: Credential,
}

impl Identity {
    pub async fn initial(args: &Args, config: &Config) -> Result<Option<Self>> {
        Self::resolve(args, config, auth::input(args, config).await?).await
    }

    /// Keep a one-use NIP-46 connection that the prompt has already checked.
    pub async fn resolve(
        args: &Args,
        config: &Config,
        input: Option<(String, Option<Signer>)>,
    ) -> Result<Option<Self>> {
        let input = input.map(|(value, signer)| (Zeroizing::new(value), signer));
        if let Some(value) = args.get("pubkey").filter(|s| !s.is_empty()) {
            let key = resolve::identifier(value)
                .await
                .context("Failed to resolve pubkey from --pubkey parameter")?;
            let credential = match input {
                Some((_, Some(signer))) => Credential::Ready(signer),
                Some((secret, None)) => Credential::Supplied(secret),
                None if config.bunker_pubkey.as_ref() == Some(&key) => Credential::Stored,
                None => Credential::Prompt,
            };
            return Ok(Some(Self { key, credential }));
        }
        if let Some((secret, signer)) = input {
            if auth::detect_secret(&secret).is_none() {
                bail!(
                    "Invalid secret format in --sec. Expected nsec, nbunksec, bunker:// URL, or 64-character hex string."
                );
            }
            return Ok(Some(Self::signed(match signer {
                Some(checked) => checked,
                None => auth::from_secret(&secret).await?,
            })));
        }
        Ok(config
            .bunker_pubkey
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|key| Self {
                key: key.to_owned(),
                credential: Credential::Stored,
            }))
    }

    fn signed(signer: Signer) -> Self {
        Self {
            key: signer.pubkey().to_owned(),
            credential: Credential::Ready(signer),
        }
    }

    pub async fn signer(&self) -> Result<Option<Signer>> {
        self.signer_with(bunker::lookup).await
    }

    pub async fn signer_with(
        &self,
        lookup: impl AsyncFnOnce(&str) -> Result<Option<String>>,
    ) -> Result<Option<Signer>> {
        match &self.credential {
            Credential::Ready(signer) => Ok(Some(signer.clone())),
            Credential::Supplied(secret) => auth::from_secret(secret).await.map(Some),
            Credential::Stored => {
                let Some(secret) = lookup(&self.key).await?.map(Zeroizing::new) else {
                    return Ok(None);
                };
                auth::from_secret(&secret).await.map(Some)
            }
            Credential::Prompt => Ok(None),
        }
    }
}

enum Color {
    White,
    Cyan,
    Green,
}

struct Item<T> {
    text: String,
    action: Option<T>,
    color: Color,
    margin: usize,
}

impl<T> Item<T> {
    fn new(text: impl Into<String>, action: T, color: Color) -> Self {
        Self {
            text: text.into(),
            action: Some(action),
            color,
            margin: 4,
        }
    }

    fn separator() -> Self {
        Self {
            text: "─".repeat(40),
            action: None,
            color: Color::White,
            margin: 4,
        }
    }

    fn display(&self, selected: bool, width: usize) -> String {
        let room = width.saturating_sub(self.margin);
        let text = if let Some(key) = self.text.strip_suffix(" ✓") {
            format!("{} ✓", ui::truncate_ansi(key, room.saturating_sub(2)))
        } else {
            ui::truncate_ansi(&self.text, room)
        };
        if self.action.is_none() {
            ui::gray(text)
        } else if selected {
            super::screen::highlight(&format!(" {text} "), true, 0)
        } else {
            match self.color {
                Color::White => ui::white(text),
                Color::Cyan => ui::cyan(text),
                Color::Green => ui::green(text),
            }
        }
    }
}

fn menu_frame<T>(
    size: Size,
    title: &str,
    subtitle: &str,
    items: &[Item<T>],
    selected: usize,
) -> Frame {
    let mut frame = Frame::new(size);
    let shown = size.rows.saturating_sub(8).max(1).min(items.len());
    let start = selected.saturating_sub(shown - 1);
    let top = (size.rows.saturating_sub(shown + 6) / 2).saturating_sub(1);
    frame.center(top, ui::cyan(ui::bold(title)));
    frame.center(top + 2, ui::gray(subtitle));
    for (i, item) in items.iter().skip(start).take(shown).enumerate() {
        let active = i + start == selected;
        frame.center_label(top + 4 + i, &item.display(active, size.cols), active);
    }
    frame.center(
        size.rows.saturating_sub(3),
        ui::gray("↑/↓ Navigate • ENTER Select • q Quit"),
    );
    frame
}

async fn select<T: Copy>(
    terminal: &mut Terminal<'_>,
    title: &str,
    subtitle: &str,
    items: &[Item<T>],
    mut selected: usize,
) -> Result<T> {
    loop {
        terminal.draw(menu_frame(terminal.size, title, subtitle, items, selected))?;
        match terminal.next().await? {
            Some(KeyCode::Up) => {
                if let Some(i) = items[..selected]
                    .iter()
                    .rposition(|item| item.action.is_some())
                {
                    selected = i;
                }
            }
            Some(KeyCode::Down) => {
                if let Some(i) = items[selected + 1..]
                    .iter()
                    .position(|item| item.action.is_some())
                {
                    selected += i + 1;
                }
            }
            Some(KeyCode::Enter) => return items[selected].action.context("Invalid selection"),
            Some(KeyCode::Char('q') | KeyCode::Esc) => return Err(Exit(0).into()),
            _ => {}
        }
    }
}

pub(super) async fn site<'a>(terminal: &mut Terminal<'_>, sites: &'a [Site]) -> Result<&'a Site> {
    if sites.len() == 1 {
        return Ok(&sites[0]);
    }
    let items = sites
        .iter()
        .map(|site| {
            let color = if site.name.is_none() {
                Color::Cyan
            } else {
                Color::Green
            };
            Item::new(
                format!("{} ({} files)", site.title, site.count),
                site,
                color,
            )
        })
        .collect::<Vec<_>>();
    select(
        terminal,
        "Select Site to Browse",
        &format!("Found {} sites", sites.len()),
        &items,
        0,
    )
    .await
}

#[derive(Clone, Copy)]
enum Choice {
    Stored(usize),
    Manual,
    Generate,
    Existing,
    Connect,
}

async fn choose_identity(
    terminal: &mut Terminal<'_>,
    keys: &[String],
    current: Option<&str>,
) -> Result<Choice> {
    let mut items = Vec::new();
    let mut selected = 0;
    for (index, key) in keys.iter().enumerate() {
        let npub = resolve::npub(key)?;
        let (label, color) = if Some(key.as_str()) == current {
            selected = index;
            (format!("{npub} ✓"), Color::Green)
        } else {
            (npub, Color::Cyan)
        };
        let mut item = Item::new(label, Choice::Stored(index), color);
        item.margin = 10;
        items.push(item);
    }
    if !items.is_empty() {
        items.push(Item::separator());
    }
    items.extend([
        Item::new("Enter npub manually", Choice::Manual, Color::White),
        Item::separator(),
        Item::new("Generate a new private key", Choice::Generate, Color::White),
        Item::new(
            "Use an existing private key",
            Choice::Existing,
            Color::White,
        ),
        Item::new("Connect to NSEC bunker", Choice::Connect, Color::White),
    ]);
    select(
        terminal,
        TITLE,
        "Select a nostr identity to browse:",
        &items,
        selected,
    )
    .await
}

async fn enter(terminal: &mut Terminal<'_>, private: bool) -> Result<Option<Identity>> {
    let (prompt, invalid) = if private {
        ("Enter private key (nsec/hex):", "Invalid private key")
    } else {
        ("Enter npub:", "Invalid npub format")
    };
    let mut value = Zeroizing::new(String::new());
    let mut error = false;
    loop {
        let mut frame = Frame::new(terminal.size);
        let row = (terminal.size.rows / 2).saturating_sub(2);
        frame.center(row, ui::cyan(ui::bold(prompt)));
        let display = if private {
            "•".repeat(value.len())
        } else {
            value.to_string()
        };
        let cursor = frame.center(row + 2, &display);
        frame.cursor(row + 2, cursor);
        if error {
            frame.center(row + 4, ui::red(invalid));
        }
        terminal.draw(frame)?;
        match terminal.next().await? {
            Some(KeyCode::Esc) => return Ok(None),
            Some(KeyCode::Backspace) => {
                value.pop();
                error = false;
            }
            Some(KeyCode::Char(c)) if c.is_ascii_graphic() => {
                value.push(c);
                error = false;
            }
            Some(KeyCode::Enter) => {
                if private {
                    if matches!(auth::detect_secret(&value), Some("nsec" | "hex"))
                        && let Ok(signer) = auth::from_secret(&value).await
                    {
                        return Ok(Some(Identity::signed(signer)));
                    }
                } else if let Ok(key) = PublicKey::from_bech32(&value) {
                    return Ok(Some(Identity {
                        key: key.to_hex(),
                        credential: Credential::Prompt,
                    }));
                }
                error = true;
                value.zeroize();
            }
            _ => {}
        }
    }
}

async fn generate(terminal: &mut Terminal<'_>) -> Result<Option<Identity>> {
    let keys = Keys::generate();
    let secret = Zeroizing::new(keys.secret_key().to_bech32()?);
    let npub = keys.public_key().to_bech32()?;
    loop {
        let size = terminal.size;
        let width = size.cols.saturating_sub(6).max(1);
        let lines = secret.len().div_ceil(width);
        let fits = size.cols >= 16 && size.rows >= lines * 2 + 5;
        let mut frame = Frame::new(size);
        if fits {
            frame.put(0, ui::green("Generated new private key"));
            frame.put(
                1,
                ui::yellow("⚠️  Save this key - it won't be shown again!"),
            );
            for (i, part) in npub.as_bytes().chunks(width).enumerate() {
                let label = if i == 0 { "npub: " } else { "      " };
                frame.put(
                    3 + lines + i,
                    ui::bold(format!("{label}{}", String::from_utf8_lossy(part))),
                );
            }
            frame.put(4 + 2 * lines, "Press Enter when you've saved the key");
        } else {
            frame.put(0, ui::yellow("Enlarge terminal to view key"));
        }
        terminal.draw(frame)?;
        if fits {
            terminal.reveal(2, &secret)?;
        }
        match terminal.next().await? {
            Some(KeyCode::Esc) => return Ok(None),
            Some(KeyCode::Enter) if fits => {
                return Ok(Some(Identity::signed(auth::from_secret(&secret).await?)));
            }
            _ => {}
        }
    }
}

pub(super) async fn identity(
    terminal: &mut Terminal<'_>,
    keys: &[String],
    current: Option<&str>,
) -> Result<Option<Identity>> {
    loop {
        let identity = match choose_identity(terminal, keys, current).await? {
            Choice::Stored(index) => Some(Identity {
                key: keys[index].clone(),
                credential: Credential::Stored,
            }),
            Choice::Manual => enter(terminal, false).await?,
            Choice::Generate => generate(terminal).await?,
            Choice::Existing => enter(terminal, true).await?,
            Choice::Connect => return Ok(None),
        };
        if identity.is_some() {
            return Ok(identity);
        }
    }
}
