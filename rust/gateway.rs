//! Loopback-only local file preview and NIP-5A site resolver.
mod cache;
mod local;
mod pages;
mod remote;

use std::{net::Ipv4Addr, path::PathBuf, process::Stdio};

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use rustic_applesauce::helpers;
use tokio::{fs, net::TcpListener, process::Command};

use crate::{Args, Config, config, default_servers, manifest, resolve, ui, unique};

const DEMO_PUBKEY: &str = "1805301ca7c1ad2f9349076cf282f905b3c1e540e88675e14b95856c40b75e33";
const FILE_RELAYS: &[&str] = &["wss://relay.nsite.lol", "wss://relay.nosto.re"];

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Site {
    pubkey: String,
    name: String,
}

fn public_key(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("npub1") || lower.starts_with("nprofile1") || helpers::is_hex_key(value) {
        helpers::normalize_to_pubkey(value)
    } else {
        None
    }
}

impl Site {
    fn new(pubkey: String, name: &str) -> Result<Self> {
        if !name.is_empty() {
            manifest::validate_id(name)?;
        }
        Ok(Self {
            pubkey,
            name: name.into(),
        })
    }

    fn target(input: Option<&str>, config: &Config) -> Result<Self> {
        if let Some(value) = input {
            let value = value.strip_prefix("nostr:").unwrap_or(value);
            if value.to_ascii_lowercase().starts_with("naddr1") {
                let address =
                    helpers::decode_address_pointer(value).context("Invalid naddr format")?;
                ensure!(
                    matches!(
                        (address.kind, address.identifier.is_empty()),
                        (15128, true) | (35128, false)
                    ),
                    "Invalid naddr format: expected a root or named nsite address"
                );
                return Self::new(address.pubkey, &address.identifier);
            }
            // Never echo a misplaced signing secret on an invalid command line.
            let key = public_key(value).context(
                "Invalid site identifier format: expected npub, hex public key or naddr",
            )?;
            return Self::new(key, "");
        }
        if let Some(value) = config.bunker_pubkey.as_deref().filter(|v| !v.is_empty()) {
            let key = public_key(value).context("Invalid bunkerPubkey in project config")?;
            println!(
                "{}",
                ui::cyan(format!(
                    "Using site from .nsite/config.json ({}...)",
                    &key[..8]
                ))
            );
            return Self::new(key, config.id.as_deref().unwrap_or_default());
        }
        Self::new(DEMO_PUBKEY.to_owned(), "")
    }

    fn from_host(hostname: &str) -> Option<Self> {
        let (label, _) = hostname.split_once('.')?;
        if label.starts_with("npub") {
            return Self::new(public_key(label)?, "").ok();
        }
        let (encoded, name) = label.split_at_checked(50)?;
        Self::new(manifest::decode_pubkey_base36(encoded).ok()?, name).ok()
    }

    fn npub(&self) -> String {
        // Site always holds a parsed, 32-byte public key.
        resolve::npub(&self.pubkey).expect("parsed public key")
    }

    fn label(&self) -> Result<String> {
        if self.name.is_empty() {
            Ok(self.npub())
        } else {
            Ok(format!(
                "{}{}",
                manifest::encode_pubkey_base36(&self.pubkey)?,
                self.name
            ))
        }
    }

    fn address(&self) -> String {
        let kind = if self.name.is_empty() { 15128 } else { 35128 };
        format!("{kind}:{}:{}", self.pubkey, self.name)
    }

    fn short_address(&self) -> String {
        self.address()
            .replace(&self.pubkey, &ui::truncate_hash(&self.pubkey))
    }

    fn cache_path(&self) -> String {
        // Keep the existing <hex>/root/ layout, with a separate namespace for
        // a named site whose literal identifier happens to be "root".
        let name = match self.name.as_str() {
            "" => "root",
            "root" => ".named-root",
            name => name,
        };
        format!("{}/{name}", self.pubkey)
    }
}

struct Options {
    redirect: String,
    cache: Option<PathBuf>,
    relays: Vec<String>,
    servers: Vec<String>,
    profile_relays: Vec<String>,
    fallback_relays: Vec<String>,
}

fn file_relays(override_list: Option<String>) -> Vec<String> {
    match override_list {
        Some(list) => resolve::parse_relays(&list),
        None => FILE_RELAYS.iter().copied().map(String::from).collect(),
    }
}

fn cache_directory(requested: Option<&str>, os: &str) -> (PathBuf, &'static str) {
    match requested {
        Some(dir) if !dir.is_empty() => (dir.into(), ""),
        _ if os == "windows" => (std::env::temp_dir().join("nsyte"), "default "),
        _ => ("/tmp/nsyte".into(), "default "),
    }
}

impl Options {
    async fn new(args: &Args, config: &Config, port: u16) -> Result<Self> {
        let target = Site::target(args.pos(0), config).map_err(|error| {
            println!(
                "{}",
                ui::red(format!(
                    "✗ {}",
                    ui::safe_text(ui::redact(&error.to_string()))
                ))
            );
            crate::Exit(1)
        })?;
        let cache = if args.flag("no-cache") {
            println!("{}", ui::yellow("⚠️  Caching disabled (--no-cache)"));
            None
        } else {
            let (path, label) = cache_directory(args.get("cache-dir"), std::env::consts::OS);
            fs::create_dir_all(&path)
                .await
                .with_context(|| format!("Cannot create cache directory: {}", path.display()))?;
            ensure!(
                !fs::symlink_metadata(&path).await?.is_symlink(),
                "Cache directory must not be a symbolic link"
            );
            println!(
                "{}",
                ui::cyan(format!(
                    "📂 Using {label}cache directory: {}",
                    path.display()
                ))
            );
            Some(fs::canonicalize(path).await?)
        };
        let mut relays = resolve::relays(args, config, false);
        if relays.is_empty() {
            println!(
                "{}",
                ui::yellow("⚠️  No relays configured; using default nsyte relays.")
            );
        }
        let fallback_relays = if relays.is_empty()
            || args.flag("use-fallbacks")
            || args.flag("use-fallback-relays")
        {
            let extra = file_relays(std::env::var("NSYTE_BROADCAST_RELAYS").ok());
            relays = unique(relays.into_iter().chain(extra));
            relays.clone()
        } else {
            Vec::new()
        };
        let mut servers = resolve::servers(args, config);
        if servers.is_empty() {
            println!(
                "{}",
                ui::yellow("⚠️  No blossom servers configured; using defaults.")
            );
        }
        if servers.is_empty() || args.flag("use-fallbacks") || args.flag("use-fallback-servers") {
            servers = unique(servers.into_iter().chain(default_servers()));
        }
        ensure!(
            !relays.is_empty(),
            "No file relays available. Please configure relays or enable fallbacks."
        );
        ensure!(
            !servers.is_empty(),
            "No blossom servers available. Please configure servers or enable fallbacks."
        );
        Ok(Self {
            redirect: format!("http://{}.localhost:{port}", target.label()?),
            cache,
            relays,
            servers,
            profile_relays: resolve::metadata_relays(),
            fallback_relays,
        })
    }

    fn welcome(&self, port: u16) {
        println!("{}", ui::green("\n🚀 Starting nsyte resolver server"));
        println!(
            "{}",
            ui::cyan(format!(
                "📡 Profile relays: {}",
                ui::display_urls(&self.profile_relays)
            ))
        );
        println!(
            "{}",
            ui::cyan(format!(
                "📁 File relays: {}",
                ui::display_urls(&self.relays)
            ))
        );
        println!(
            "{}",
            ui::cyan(format!(
                "💾 Blossom servers: {}",
                ui::display_urls(&self.servers)
            ))
        );
        println!(
            "{}",
            ui::cyan(format!("🌐 Server URL: http://localhost:{port}"))
        );
        for line in [
            "\nAccess nsites via:".to_owned(),
            format!("  Root site: http://{{npub}}.localhost:{port}/path/to/file"),
            format!("  Named site: http://{{base36pubkey}}{{dtag}}.localhost:{port}/path/to/file"),
            format!("Example: http://npub1abc123.localhost:{port}/index.html"),
            format!(
                "Example: http://0123456789abcdefghijklmnopqrstuvwxyz0123456789abcdblog.localhost:{port}/index.html"
            ),
            format!("\nNote: http://localhost:{port} redirects to:"),
            format!("{}\n", self.redirect),
        ] {
            println!("{}", ui::gray(line));
        }
        println!(
            "{}",
            ui::yellow(
                "\n⚠ Security note: All nsites share the same localhost origin. localStorage/sessionStorage data is not isolated between sites."
            )
        );
    }
}

fn browser_commands(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["open"],
        "windows" => &["cmd"],
        "linux" => &[
            "xdg-open",
            "firefox",
            "google-chrome",
            "chromium-browser",
            "sensible-browser",
        ],
        _ => &[],
    }
}

fn browser_command(name: &str, url: &str) -> Command {
    let mut child = Command::new(name);
    if name == "cmd" {
        child.args(["/c", "start", ""]);
    }
    child.arg(url);
    child
}

async fn open_browser(url: &str, commands: &[&str]) {
    for (index, name) in commands.iter().enumerate() {
        if browser_command(name, url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .is_ok_and(|status| status.success())
        {
            let message = if index == 0 {
                "🌐 Browser opened automatically".to_owned()
            } else {
                format!("🌐 Browser opened with {name}")
            };
            println!("{}", ui::green(message));
            return;
        }
    }
    println!(
        "{}",
        ui::yellow(format!(
            "⚠️  Could not auto-open browser. Please manually open: {url}"
        ))
    );
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let terminate = async {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok()?;
            term.recv().await
        };
        tokio::select! {
            Some(()) = terminate => (),
            _ = tokio::signal::ctrl_c() => (),
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

async fn app(args: &Args, port: u16) -> Result<Router> {
    if args.command == "serve" {
        local::router(args.get("dir").unwrap_or("."), port).await
    } else {
        let options = Options::new(args, &config::load(args)?, port).await?;
        options.welcome(port);
        Ok(remote::router(options))
    }
}

async fn start(
    args: &Args,
    listener: TcpListener,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let local = args.command == "serve";
    let port = listener.local_addr()?.port();
    println!("{}", ui::gray("\nPress Ctrl+C to stop the server\n"));
    eprintln!("Listening on http://127.0.0.1:{port}/");
    if !local && !args.flag("no-open") {
        tokio::spawn(async move {
            open_browser(
                &format!("http://localhost:{port}"),
                browser_commands(std::env::consts::OS),
            )
            .await;
        });
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(stop)
        .await?;
    if !local {
        println!("{}", ui::yellow("\n🛑 Shutting down server..."));
    }
    Ok(())
}

fn port_for(args: &Args) -> Result<u16> {
    let default = if args.command == "serve" { 8080 } else { 6798 };
    // Cliffy treats zero as a request for the command default. A malformed
    // value must never fall back to a port the caller did not select.
    Ok(args
        .get("port")
        .map(str::parse::<u16>)
        .transpose()
        .context("Invalid port number")?
        .filter(|port| *port != 0)
        .unwrap_or(default))
}

/// Start the requested preview or resolver on the IPv4 loopback interface.
pub async fn run(args: &Args) -> Result<()> {
    let port = port_for(args)?;
    let app = app(args, port).await?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("Could not bind to 127.0.0.1:{port}"))?;
    start(args, listener, app, shutdown()).await
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

fn response(status: StatusCode, mime: &str, body: impl Into<Body>) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .body(body.into())
        .expect("content types are generated internally")
}

/// Parse a single HTTP byte range. Unknown syntax asks for the whole file.
fn byte_range(request: &str, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let (from, to) = request.strip_prefix("bytes=")?.split_once('-')?;
    if from.is_empty() {
        return Some((size.saturating_sub(to.parse().ok()?), last));
    }
    let end = if to.is_empty() {
        last
    } else {
        to.parse::<u64>().ok()?.min(last)
    };
    Some((from.parse().ok()?, end))
}

#[cfg(test)]
mod tests;
