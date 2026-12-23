//! Site resolution, stale-while-revalidate manifest lookups and HTTP responses.
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode as Status, Uri, header},
    response::Response,
};
use percent_encoding::percent_decode_str;
use serde_json::json;
use tokio::sync::Mutex;

use super::{
    Options, Site, byte_range,
    cache::{Cache, Encoding},
    header_value, pages, response,
};
use crate::{Event, FileEntry, files, manifest, relay, resolve, ui, unique};

const DEFAULT_FILES: &[&str] = &[
    "index.html",
    "index.htm",
    "README.md",
    "docs/index.html",
    "dist/index.html",
    "public/index.html",
    "build/index.html",
    "404.html",
    "docs/404.html",
];
const INVALID_REQUEST: &str = "Invalid request. Use npub subdomain for root sites (e.g., npub1xxx.localhost) or NIP-5A format for named sites (e.g., {base36pubkey}{dtag}.localhost)";
const SECURITY: &[(&str, &str)] = &[
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src * data: blob:; media-src * data: blob:; font-src * data:; connect-src 'self' wss: https:; frame-src 'none'; object-src 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "same-origin"),
    (
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()",
    ),
];

struct Manifest {
    event: Event,
    files: Vec<FileEntry>,
    servers: Vec<String>,
}

impl Manifest {
    fn new(event: Event) -> Self {
        let mut files = event.files();
        files.sort_by(|a, b| files::path_order(&a.path, &b.path));
        let servers = manifest::servers(&event);
        Self {
            event,
            files,
            servers,
        }
    }

    fn newer_than(&self, current: &Self) -> bool {
        (self.event.created_at, &self.event.id) > (current.event.created_at, &current.event.id)
    }

    /// An older mirror must never bring back files removed by a newer,
    /// intentionally empty manifest.
    fn retain_newest(current: &mut Option<Self>, retry: relay::Seen) {
        let candidate = Self::new(retry.event);
        if current.as_ref().is_none_or(|old| candidate.newer_than(old)) {
            *current = Some(candidate);
        }
    }
}

#[derive(Default)]
struct SiteState {
    current: Option<Arc<Manifest>>,
    fetching: bool,
    updates: HashMap<String, u64>,
}

struct Gateway {
    options: Options,
    cache: Cache,
    sites: Mutex<HashMap<Site, Arc<Mutex<SiteState>>>>,
}

pub(super) fn router(options: Options) -> Router {
    let cache = Cache::new(options.cache.clone());
    let gateway = Arc::new(Gateway {
        options,
        cache,
        sites: Mutex::default(),
    });
    Router::new().fallback(handle).with_state(gateway)
}

fn might_be_html(path: &str) -> bool {
    path.ends_with(".html") || path.ends_with(".htm") || path.ends_with('/') || !path.contains('.')
}

fn supports(header: &str, encoding: &str) -> bool {
    header.split(',').any(|value| {
        let mut parts = value.split(';');
        parts.next().unwrap().trim().eq_ignore_ascii_case(encoding)
            && !parts.any(|part| {
                part.trim()
                    .strip_prefix("q=")
                    .is_some_and(|q| q.parse::<f32>().unwrap_or_default() <= 0.0)
            })
    })
}

fn uncompressed(path: &str) -> &str {
    path.strip_suffix(".br")
        .or_else(|| path.strip_suffix(".gz"))
        .unwrap_or(path)
}

/// Prefer compressed variants of a given filename before checking the next
/// directory index. Keep all usable representations for download failover.
fn candidates<'a>(
    files: &'a [FileEntry],
    path: &str,
    accept: &str,
) -> Vec<(&'a FileEntry, Encoding)> {
    let encodings = [
        (Encoding::Brotli, supports(accept, "br")),
        (Encoding::Gzip, supports(accept, "gzip")),
        (Encoding::Raw, true),
    ];
    let variants = |base: &str| {
        let mut result = vec![];
        for (encoding, available) in encodings {
            if available {
                let name = format!("{base}{}", encoding.suffix());
                if let Some(file) = files
                    .iter()
                    .find(|f| f.path.trim_start_matches('/') == name && !f.sha256.is_empty())
                {
                    result.push((file, encoding));
                }
            }
        }
        result
    };
    if path == "/" {
        for name in DEFAULT_FILES {
            let found = variants(name);
            if !found.is_empty() {
                return found;
            }
        }
        return vec![];
    }
    let base = path.trim_start_matches('/');
    let direct = variants(base);
    if !direct.is_empty() {
        return direct;
    }
    if path.ends_with('/') || !path.contains('.') {
        for index in &DEFAULT_FILES[..3] {
            let found = variants(&format!("{}/{index}", base.trim_end_matches('/')));
            if !found.is_empty() {
                return found;
            }
        }
    }
    variants("404.html")
}

fn affected(path: &str, old: &[FileEntry], new: &[FileEntry]) -> bool {
    if path == "/" || old.is_empty() || new.is_empty() {
        return true;
    }
    let matches = |file: &FileEntry| {
        let file_path = uncompressed(file.path.trim_start_matches('/'));
        let relative = path.trim_start_matches('/');
        file_path == relative
            || file_path == "404.html"
            || (path.ends_with('/') && file_path.starts_with(relative))
            || (!relative.contains('.')
                && file_path
                    .strip_prefix(relative)
                    .is_some_and(|rest| rest.starts_with('/')))
    };
    old.iter().any(matches) || new.iter().any(matches)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Gateway {
    async fn state(&self, site: &Site) -> Arc<Mutex<SiteState>> {
        let mut sites = self.sites.lock().await;
        sites.entry(site.clone()).or_default().clone()
    }

    async fn fetch(&self, site: &Site) -> anyhow::Result<Option<Manifest>> {
        let name = (!site.name.is_empty()).then_some(site.name.as_str());
        let display = resolve::display_name(&site.pubkey).await;
        let address = if let Some(id) = name {
            format!("NAMED:{display}:{id}")
        } else {
            format!("ROOT:{display}")
        };
        println!(
            "{}",
            ui::gray(format!("  → Fetching outbox relays for {display}..."))
        );
        println!(
            "{}",
            ui::gray(format!(
                "  → Fetching file list for {} from {} relays...",
                ui::cyan(address),
                self.options.relays.len()
            ))
        );
        let trusted = relay::trusted(&self.options.relays, &site.pubkey, name).await?;
        println!(
            "{}",
            ui::gray(format!(
                "  → Found relay list with {} relays",
                trusted.outboxes.len()
            ))
        );
        let mut found = trusted.manifest.map(|seen| Manifest::new(seen.event));
        let empty =
            |manifest: &Option<Manifest>| manifest.as_ref().is_none_or(|m| m.files.is_empty());
        if empty(&found) && !self.options.fallback_relays.is_empty() {
            println!(
                "{}",
                ui::gray(format!(
                    "  → No files returned, retrying with fallback relays ({})...",
                    self.options.fallback_relays.len()
                ))
            );
            if let Some(retry) =
                relay::manifest(&self.options.fallback_relays, &site.pubkey, name).await?
            {
                Manifest::retain_newest(&mut found, retry);
            }
        }
        if empty(&found) && !self.options.profile_relays.is_empty() {
            let relays = unique(
                trusted
                    .relays
                    .into_iter()
                    .chain(self.options.profile_relays.clone()),
            );
            if let Some(retry) = relay::manifest(&relays, &site.pubkey, name).await? {
                Manifest::retain_newest(&mut found, retry);
            }
        }
        Ok(found)
    }

    async fn refresh(&self, site: Site, slot: Arc<Mutex<SiteState>>) {
        let result = self.fetch(&site).await;
        let mut state = slot.lock().await;
        self.apply(&site, &mut state, result).await;
    }

    async fn apply(
        &self,
        site: &Site,
        state: &mut SiteState,
        result: anyhow::Result<Option<Manifest>>,
    ) {
        state.fetching = false;
        let latest = match result {
            Ok(Some(latest)) => latest,
            Ok(None) => {
                if state.current.as_ref().is_some_and(|m| m.files.is_empty()) {
                    state.current = None;
                    println!("{}", ui::yellow("  → Manifest no longer exists"));
                } else if state.current.is_none() {
                    println!(
                        "{}",
                        ui::yellow("  → No files found after retry (removed from cache)")
                    );
                } else {
                    println!(
                        "{}",
                        ui::gray(
                            "  → No files returned from update check (keeping existing cache)"
                        )
                    );
                }
                return;
            }
            Err(err) => {
                println!(
                    "{}",
                    ui::red(format!("  → Failed to fetch file list: {err}"))
                );
                return;
            }
        };
        let count = latest.files.len();
        if let Some(old) = state.current.clone() {
            if !latest.newer_than(&old) {
                println!(
                    "{}",
                    ui::gray(format!("  → No updates found ({count} files)"))
                );
                return;
            }
            if old.files.is_empty() && count > 0 {
                println!(
                    "{}",
                    ui::yellow("  → Files added to previously empty manifest")
                );
            }
            let now = now_ms();
            for (path, timestamp) in &mut state.updates {
                if affected(path, &old.files, &latest.files) {
                    *timestamp = now.max(timestamp.saturating_add(1));
                    println!(
                        "{}",
                        ui::yellow("  → Current path affected by updates, client should refresh")
                    );
                }
            }
        }
        let event = &latest.event;
        let short = &event.id[..16];
        let age = ui::age(event.created_at);
        if count == 0 {
            println!(
                "{}",
                ui::yellow(format!(
                    "  → Manifest found (id: {short}..., age: {age}) but contains no files"
                ))
            );
        } else {
            println!("{}", ui::gray(format!("  → Found {count} files")));
            println!(
                "{}",
                ui::gray(format!(
                    "  → Manifest id: {short}... (age: {age}, kind {})",
                    event.kind
                ))
            );
        }
        if !latest.servers.is_empty() {
            println!(
                "{}",
                ui::gray(format!(
                    "  → Found {} servers in manifest (id: {short}..., age: {age})",
                    latest.servers.len()
                ))
            );
        }
        self.cache.save_manifest(site, event).await;
        state.current = Some(Arc::new(latest));
    }

    fn schedule(
        self: &Arc<Self>,
        site: &Site,
        slot: &Arc<Mutex<SiteState>>,
        state: &mut SiteState,
    ) {
        if !state.fetching {
            state.fetching = true;
            if state.current.is_some() {
                println!(
                    "{}",
                    ui::gray(format!(
                        "  → Checking for updates in background from {} relays...",
                        self.options.relays.len()
                    ))
                );
            }
            let (gateway, site, slot) = (self.clone(), site.clone(), slot.clone());
            tokio::spawn(async move { gateway.refresh(site, slot).await });
        }
    }

    async fn check(self: &Arc<Self>, site: &Site, uri: &Uri) -> Response {
        let mut path = String::new();
        let mut since = 0;
        for (key, value) in url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        {
            match key.as_ref() {
                "path" => path = value.into_owned(),
                "since" => since = value.parse::<u64>().unwrap_or(u64::MAX),
                _ => {}
            }
        }
        if path.is_empty() {
            return response(
                Status::BAD_REQUEST,
                "application/json",
                json!({"error":"Missing path parameter"}).to_string(),
            );
        }
        let state = self.sites.lock().await.get(site).cloned();
        let last = if let Some(slot) = state {
            let mut state = slot.lock().await;
            // A page may be the only tab open. Its periodic check should also
            // discover new manifests without waiting for another navigation.
            if state.current.is_some() && state.updates.contains_key(&path) {
                self.schedule(site, &slot, &mut state);
            }
            state.updates.get(&path).copied().unwrap_or_default()
        } else {
            0
        };
        let mut result = response(
            Status::OK,
            "application/json",
            json!({"hasUpdate": last > since, "timestamp": last}).to_string(),
        );
        result
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
        result
    }

    async fn serve(
        self: &Arc<Self>,
        site: Site,
        uri: &Uri,
        headers: &HeaderMap,
        start: Instant,
    ) -> Response {
        if uri.path() == "/_nsyte/check-updates" {
            return self.check(&site, uri).await;
        }
        let Ok(path) = percent_decode_str(uri.path()).decode_utf8() else {
            return response(Status::BAD_REQUEST, "text/plain", "Invalid request path");
        };
        let slot = self.state(&site).await;
        let mut state = slot.lock().await;
        if state.current.is_none() && !state.fetching {
            if self.options.cache.is_some() {
                println!(
                    "{}",
                    ui::gray(format!(
                        "  → Checking disk cache for {}...",
                        site.short_address()
                    ))
                );
                if let Some(event) = self.cache.load_manifest(&site).await {
                    let manifest = Manifest::new(event);
                    println!(
                        "{}",
                        ui::gray(format!(
                            "  → Loaded {} files from disk cache",
                            manifest.files.len()
                        ))
                    );
                    state.current = Some(Arc::new(manifest));
                } else {
                    println!(
                        "{}",
                        ui::gray("  → No manifest.json found in disk cache (will fetch file list)")
                    );
                }
            }
            if state.current.is_none() && !might_be_html(&path) {
                println!(
                    "{}",
                    ui::yellow(format!(
                        "  → File not found (no cache) - {}ms",
                        start.elapsed().as_millis()
                    ))
                );
                return response(Status::NOT_FOUND, "text/plain", "File not found");
            }
        }
        let loading = if state.fetching {
            "still loading"
        } else {
            "first visit"
        };
        self.schedule(&site, &slot, &mut state);
        if might_be_html(&path) {
            state.updates.entry(path.to_string()).or_default();
        }
        let current = state.current.clone();
        drop(state);
        let Some(manifest) = current else {
            let profile = resolve::profile(&site.pubkey).await;
            let mut result = response(
                Status::OK,
                "text/html",
                pages::status(&site, profile.as_ref(), true),
            );
            result.headers_mut().insert("refresh", "2".parse().unwrap());
            println!(
                "{}",
                ui::blue(format!(
                    "  → Loading page served ({loading}) - {}ms",
                    start.elapsed().as_millis()
                ))
            );
            return result;
        };
        if manifest.files.is_empty() {
            let profile = resolve::profile(&site.pubkey).await;
            println!(
                "{}",
                ui::yellow(format!(
                    "  → Manifest found but no files - {}ms",
                    start.elapsed().as_millis()
                ))
            );
            return response(
                Status::OK,
                "text/html",
                pages::status(&site, profile.as_ref(), false),
            );
        }
        self.file(&site, &manifest, &path, headers, start).await
    }

    async fn file(
        &self,
        site: &Site,
        manifest: &Manifest,
        path: &str,
        headers: &HeaderMap,
        start: Instant,
    ) -> Response {
        let options = candidates(
            &manifest.files,
            path,
            header_value(headers, "accept-encoding"),
        );
        if options.is_empty() {
            if path == "/" {
                println!(
                    "{}",
                    ui::gray(format!(
                        "  → Directory listing served - {}ms",
                        start.elapsed().as_millis()
                    ))
                );
                return response(
                    Status::OK,
                    "text/html",
                    pages::listing(site, &manifest.files),
                );
            }
            println!(
                "{}",
                ui::red(format!(
                    "  → File not found: {} (no 404.html available) - {}ms",
                    ui::safe_text(path),
                    start.elapsed().as_millis()
                ))
            );
            if might_be_html(path) || header_value(headers, "accept").contains("text/html") {
                return response(Status::NOT_FOUND, "text/html", pages::not_found(path));
            }
            return response(
                Status::NOT_FOUND,
                "text/plain",
                format!("File not found: {}", pages::escape(path)),
            );
        }
        for (file, encoding) in options {
            if let Some(data) = self
                .cache
                .blob(
                    site,
                    file,
                    encoding,
                    &manifest.servers,
                    &self.options.servers,
                )
                .await
            {
                return serve_file(site, file, encoding, data, path, headers, start);
            }
        }
        println!(
            "{}",
            ui::red(format!(
                "  → Failed to download any version of the file - {}ms",
                start.elapsed().as_millis()
            ))
        );
        response(
            Status::INTERNAL_SERVER_ERROR,
            "text/plain",
            "Failed to download file from any server",
        )
    }
}

fn serve_file(
    site: &Site,
    file: &FileEntry,
    encoding: Encoding,
    mut data: Bytes,
    path: &str,
    headers: &HeaderMap,
    start: Instant,
) -> Response {
    let etag = format!("\"{}\"", file.sha256);
    let name = file
        .path
        .strip_suffix(encoding.suffix())
        .unwrap_or(&file.path);
    let mut result = Response::builder()
        .header(header::ETAG, &etag)
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .header(header::VARY, "Accept-Encoding");
    if header_value(headers, "if-none-match")
        .split(',')
        .map(str::trim)
        .any(|value| value == "*" || value.trim_start_matches("W/") == etag)
    {
        println!(
            "{}",
            ui::gray(format!(
                "  → 304 Not Modified {} - {}ms",
                ui::cyan(ui::safe_text(name)),
                start.elapsed().as_millis()
            ))
        );
        return result
            .status(Status::NOT_MODIFIED)
            .body(Body::empty())
            .unwrap();
    }
    let fallback = name.ends_with("404.html") && path != "/404.html";
    let mime = files::content_type(name);
    let mut status = if fallback {
        Status::NOT_FOUND
    } else {
        Status::OK
    };
    if !fallback && mime.split(';').next() == Some("text/html") {
        data = pages::inject(&data, site, path).into();
    }
    let len = data.len() as u64;
    result = result
        .header(header::CONTENT_TYPE, &mime)
        .header(header::ACCEPT_RANGES, "bytes");
    if !fallback && let Some((from, to)) = byte_range(header_value(headers, "range"), len) {
        if from > to {
            return result
                .status(Status::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())
                .unwrap();
        }
        status = Status::PARTIAL_CONTENT;
        result = result.header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"));
        data = data.slice(from as usize..=to as usize);
    }
    let suffix = if fallback { " [404]" } else { "" };
    println!(
        "{}",
        ui::gray(format!(
            "  → Served {} {}... ({}) - {}ms{suffix}",
            ui::cyan(ui::safe_text(name)),
            &file.sha256[..10],
            pages::size(data.len() as u64),
            start.elapsed().as_millis()
        ))
    );
    println!(
        "{}",
        ui::blue(format!(
            "  → Headers: Content-Type: {mime}, ETag: \"{}...\"",
            &file.sha256[..16]
        ))
    );
    result
        .status(status)
        .header(header::CONTENT_LENGTH, data.len())
        .body(Body::from(data))
        .unwrap()
}

async fn handle(State(gateway): State<Arc<Gateway>>, uri: Uri, headers: HeaderMap) -> Response {
    let start = Instant::now();
    let host = header_value(&headers, "host").split(':').next().unwrap();
    let mut result = if matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0") {
        let location = format!(
            "{}{}",
            gateway.options.redirect,
            uri.path_and_query().map_or("/", |path| path.as_str())
        );
        println!(
            "{}",
            ui::cyan(format!(
                "→ Redirecting to {} - {}ms",
                ui::display_url(&location),
                start.elapsed().as_millis()
            ))
        );
        Response::builder()
            .status(Status::FOUND)
            .header(header::LOCATION, location)
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::empty())
            .unwrap()
    } else if let Some(site) = Site::from_host(host) {
        println!(
            "{}",
            ui::green(format!("✓ Resolved {host} → {}", site.short_address()))
        );
        gateway.serve(site, &uri, &headers, start).await
    } else {
        println!(
            "{}",
            ui::red(format!(
                "✗ Invalid request (unrecognized hostname format) - {}ms",
                start.elapsed().as_millis()
            ))
        );
        response(Status::BAD_REQUEST, "text/plain", INVALID_REQUEST)
    };
    for &(key, value) in SECURITY {
        result.headers_mut().insert(key, value.parse().unwrap());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            sha256: "a".repeat(64),
            ..Default::default()
        }
    }

    #[test]
    fn default_and_fallback_order_checks_only_available_encodings() {
        let files = [file("/404.html.br"), file("404.html.gz"), file("/404.html")];
        for (encoding, expected) in [
            ("gzip, br", Encoding::Brotli),
            ("br", Encoding::Brotli),
            ("gzip", Encoding::Gzip),
            ("br;q=0, GZIP", Encoding::Gzip),
            ("", Encoding::Raw),
        ] {
            let found = candidates(&files, "/missing", encoding);
            assert_eq!(found[0].1, expected);
        }
        assert_eq!(
            candidates(&files[1..], "/no.js", "gzip, br")[0].1,
            Encoding::Gzip
        );
        let empty = FileEntry {
            path: "404.html".into(),
            ..Default::default()
        };
        assert!(candidates(&[empty], "/no.js", "gzip, br").is_empty());
        let files = [
            file("docs/index.html"),
            file("README.md"),
            file("dist/index.html"),
            file("/index.htm.gz"),
        ];
        assert_eq!(candidates(&files, "/", "gzip")[0].0.path, "/index.htm.gz");
        assert_eq!(candidates(&files, "/", "br")[0].0.path, "README.md");
        assert_eq!(
            candidates(&files, "/docs", "gzip")[0].0.path,
            "docs/index.html"
        );
        assert_eq!(
            candidates(&files, "/dist/", "br")[0].0.path,
            "dist/index.html"
        );
        assert!(candidates(&files, "/missing", "").is_empty());
    }

    #[test]
    fn fallback_mirrors_never_revive_a_deleted_site() {
        let mut current = Some(Manifest::new(Event {
            created_at: 20,
            ..Event::default()
        }));
        for timestamp in [10, 21] {
            let event = Event {
                created_at: timestamp,
                tags: vec![vec!["path".into(), "/index.html".into(), "a".repeat(64)]],
                ..Event::default()
            };
            Manifest::retain_newest(
                &mut current,
                relay::Seen {
                    event,
                    relays: vec![],
                },
            );
            assert_eq!(current.as_ref().unwrap().files.is_empty(), timestamp == 10);
        }
    }

    #[test]
    fn updates_cover_indexes_aliases_and_deleted_files() {
        let old = [file("/docs/index.html.br"), file("old.html")];
        let new = [file("/new.html"), file("/docs/index.html.gz")];
        for path in ["/", "/docs/", "/docs", "/new.html", "/old.html"] {
            assert!(affected(path, &old, &new));
        }
        assert!(!affected("/doc", &old, &new));
        assert!(!affected("/other/", &old, &new));
        assert!(affected("/docs/", &[], &new));
        assert!(affected("/path", &old, &[]));
        assert!(affected("/gone", &old, &[file("/404.html")]));
    }

    #[tokio::test]
    async fn refresh_retries_empty_mirrors_and_only_notifies_affected_pages() {
        use crate::gateway::tests::{author, entry, event, options};
        use crate::relay::mock::MockRelay;
        use rustic_applesauce::signers::PrivateKeySigner;

        let primary = MockRelay::start(vec![]).await;
        let fallback = MockRelay::start(vec![]).await;
        let metadata = MockRelay::start(vec![]).await;
        let mut options = options(primary.relays(), vec![], None);
        options.fallback_relays = fallback.relays();
        options.profile_relays = metadata.relays();
        let gateway = Arc::new(Gateway {
            options,
            cache: Cache::new(None),
            sites: Mutex::default(),
        });
        let signer = PrivateKeySigner::new();
        let first = event(&signer, "", 10, &[entry("index.html", b"first")], &[]).await;
        let second = event(&signer, "", 11, &[entry("index.html", b"second")], &[]).await;
        let site = author(&first);
        let slot = gateway.state(&site).await;
        gateway.refresh(site.clone(), slot.clone()).await;
        assert!(slot.lock().await.current.is_none());
        for relay in [&primary, &fallback, &metadata] {
            assert!(!relay.frames().is_empty());
        }

        let poll = Uri::from_static("/_nsyte/check-updates?path=%2F");
        let before_load = gateway.check(&site, &poll).await;
        assert_eq!(before_load.status(), Status::OK);
        assert!(!slot.lock().await.fetching);

        // A newly signed empty manifest still supersedes an older empty one.
        for timestamp in [8, 9] {
            let empty = event(&signer, "", timestamp, &[], &[]).await;
            primary.replace(vec![empty.clone()]);
            gateway.refresh(site.clone(), slot.clone()).await;
            let state = slot.lock().await;
            let current = state.current.as_ref().unwrap();
            assert!(current.files.is_empty());
            assert_eq!(current.event.id, empty.id);
        }
        primary.replace(vec![first.clone()]);
        gateway.refresh(site.clone(), slot.clone()).await;
        {
            let mut state = slot.lock().await;
            assert_eq!(state.current.as_ref().unwrap().event.id, first.id);
            state.updates.insert("/".into(), 5);
            state.updates.insert("/other.html".into(), 7);
        }
        let unknown = Uri::from_static("/_nsyte/check-updates?path=%2Funvisited.html");
        let reply = gateway.check(&site, &unknown).await;
        let body = axum::body::to_bytes(reply.into_body(), 1024).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            json!({"hasUpdate":false,"timestamp":0})
        );
        assert!(!slot.lock().await.fetching);

        // A replay of the current event must leave both clocks untouched.
        gateway.refresh(site.clone(), slot.clone()).await;
        assert_eq!(slot.lock().await.updates["/"], 5);
        primary.replace(vec![second.clone()]);
        gateway.refresh(site, slot.clone()).await;
        {
            let state = slot.lock().await;
            assert_eq!(state.current.as_ref().unwrap().event.id, second.id);
            assert!(state.updates["/"] > 5);
            assert_eq!(state.updates["/other.html"], 7);
        }
        relay::close().await;
    }

    #[tokio::test]
    async fn no_manifest_does_not_replace_a_valid_last_known_manifest() {
        let options = Options {
            redirect: String::new(),
            cache: None,
            relays: vec![],
            profile_relays: vec![],
            fallback_relays: vec![],
            servers: vec![],
        };
        let gateway = Arc::new(Gateway {
            options,
            cache: Cache::new(None),
            sites: Mutex::default(),
        });
        let site = Site::target(None, &crate::Config::default()).unwrap();
        let slot = gateway.state(&site).await;
        gateway.refresh(site.clone(), slot.clone()).await;
        assert!(slot.lock().await.current.is_none());
        slot.lock().await.current = Some(Arc::new(Manifest::new(Event::default())));
        gateway.refresh(site.clone(), slot.clone()).await;
        assert!(slot.lock().await.current.is_none());
        slot.lock().await.fetching = true;
        let result = gateway
            .serve(
                site.clone(),
                &Uri::from_static("/"),
                &HeaderMap::new(),
                Instant::now(),
            )
            .await;
        assert_eq!(result.headers()["refresh"], "2");
        slot.lock().await.current = Some(Arc::new(Manifest {
            event: Event::default(),
            files: vec![file("index.html")],
            servers: vec![],
        }));
        gateway.refresh(site.clone(), slot.clone()).await;
        let mut state = slot.lock().await;
        state.fetching = true;
        gateway
            .apply(&site, &mut state, Err(anyhow::anyhow!("Unavailable relay")))
            .await;
        assert!(state.current.is_some());
        assert!(!state.fetching);
        relay::close().await;
    }
}
