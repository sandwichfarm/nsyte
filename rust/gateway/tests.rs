//! Loopback-only tests use fresh ports, temporary roots and ephemeral keys.
use std::{
    collections::HashMap,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{body::Bytes, extract::State, http::Uri};
use reqwest::{Client, RequestBuilder, Response as Reply};
use rustic_applesauce::{
    EventTemplate,
    signers::{PrivateKeySigner, Signer},
};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::task::JoinHandle;

use super::*;
use crate::{
    Event, FileEntry, files,
    relay::{self, mock::MockRelay},
};

const KEY: &str = "266815e0c9210dfa324c6cba3573b14bee49da4209a9456f9484e5106cd408a5";
const NPUB: &str = "npub1ye5ptcxfyyxl5vjvdjar2ua3f0hynkjzpx552mu5snj3qmx5pzjscpknpr";

struct Server {
    url: String,
    client: Client,
    task: JoinHandle<()>,
}

impl Server {
    async fn start(app: Router) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, client, task }
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.client.get(format!("{}{path}", self.url))
    }

    fn site(&self, site: &Site, path: &str) -> RequestBuilder {
        self.get(path)
            .header("host", format!("{}.localhost", site.label().unwrap()))
    }

    async fn ready(&self, site: &Site, path: &str) -> Reply {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let reply = self.site(site, path).send().await.unwrap();
                if !reply.headers().contains_key("refresh") {
                    break reply;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("resolver never left loading state")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Keep the only blocking worker paused until the test has queued the
/// operations whose order matters. This avoids timing-dependent sleeps.
pub(super) fn with_paused_worker<F: Future<Output = ()>>(
    test: impl FnOnce(std::sync::mpsc::Sender<()>) -> F,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (release, wait) = std::sync::mpsc::channel();
        let worker =
            tokio::task::spawn_blocking(move || wait.recv_timeout(Duration::from_secs(10)));
        test(release).await;
        worker.await.unwrap().unwrap();
    });
}

fn root() -> Site {
    Site::target(Some(NPUB), &Config::default()).unwrap()
}

pub(super) fn entry(path: &str, data: &[u8]) -> FileEntry {
    FileEntry {
        path: path.into(),
        sha256: files::hash(data),
        size: data.len() as u64,
        content_type: files::content_type(path),
    }
}

async fn signed(
    signer: &PrivateKeySigner,
    kind: u64,
    created_at: u64,
    tags: Vec<Vec<String>>,
) -> Event {
    signer
        .sign_event(EventTemplate {
            kind,
            created_at,
            tags,
            content: String::new(),
        })
        .await
        .unwrap()
        .try_into()
        .unwrap()
}

pub(super) async fn event(
    signer: &PrivateKeySigner,
    name: &str,
    time: u64,
    files: &[FileEntry],
    servers: &[&str],
) -> Event {
    let config = Config {
        id: Some(name.into()),
        servers: servers.iter().map(|s| s.to_string()).collect(),
        ..Config::default()
    };
    let template = manifest::site(files, &config, time);
    signed(signer, template.kind.into(), time, template.tags).await
}

pub(super) fn author(event: &Event) -> Site {
    Site::new(event.pubkey.clone(), event.tag("d").unwrap_or_default()).unwrap()
}

fn check_security(response: &Reply) {
    let h = response.headers();
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("object-src 'none'")
    );
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["referrer-policy"], "same-origin");
    assert_eq!(
        h["permissions-policy"],
        "camera=(), microphone=(), geolocation=()"
    );
}

pub(super) fn options(
    relays: Vec<String>,
    servers: Vec<String>,
    cache: Option<PathBuf>,
) -> Options {
    Options {
        redirect: format!("http://{NPUB}.localhost:6798"),
        relays,
        servers,
        cache,
        profile_relays: vec![],
        fallback_relays: vec![],
    }
}

fn compressed(text: &[u8], brotli: bool) -> Vec<u8> {
    if brotli {
        let mut bytes = vec![];
        {
            let mut writer = brotli::CompressorWriter::new(&mut bytes, 4096, 5, 22);
            writer.write_all(text).unwrap();
        }
        bytes
    } else {
        let mut writer = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        writer.write_all(text).unwrap();
        writer.finish().unwrap()
    }
}

async fn mirror(blobs: &[&[u8]]) -> (Server, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let blobs: HashMap<_, _> = blobs
        .iter()
        .map(|bytes| (files::hash(bytes), Bytes::copy_from_slice(bytes)))
        .collect();
    type Store = (Arc<HashMap<String, Bytes>>, Arc<AtomicUsize>);
    let app = Router::new()
        .fallback(
            |uri: Uri, State((data, requests)): State<Store>| async move {
                requests.fetch_add(1, Ordering::SeqCst);
                match data.get(uri.path().trim_start_matches('/')) {
                    Some(data) => (StatusCode::OK, data.clone()),
                    None => (StatusCode::NOT_FOUND, Bytes::default()),
                }
            },
        )
        .with_state((Arc::new(blobs), requests.clone()));
    (Server::start(app).await, requests)
}

#[test]
fn cli_targets_and_hostname_rules_match_nip5a() {
    let empty = Config::default();
    let demo = Site::target(None, &empty).unwrap();
    assert_eq!(demo.pubkey, DEMO_PUBKEY);
    assert_eq!(demo.address(), format!("15128:{DEMO_PUBKEY}:"));
    assert_eq!(root().pubkey, KEY);
    assert_eq!(root().label().unwrap(), NPUB);
    assert_eq!(Site::target(Some(KEY), &empty).unwrap(), root());
    assert_eq!(
        Site::from_host(&format!("{NPUB}.localhost")).unwrap(),
        root()
    );
    let pointer = |kind| {
        rustic_applesauce::helpers::naddr_encode(&rustic_applesauce::helpers::AddressPointer {
            kind,
            pubkey: KEY.into(),
            identifier: String::new(),
            relays: vec![],
        })
        .unwrap()
    };
    assert_eq!(Site::target(Some(&pointer(15128)), &empty).unwrap(), root());
    assert!(Site::target(Some(&pointer(35128)), &empty).is_err());
    assert!(Site::target(Some(&pointer(30023)), &empty).is_err());
    assert!(Site::target(Some(&pointer(65536 + 15128)), &empty).is_err());
    let profile = helpers::nprofile_encode(&helpers::ProfilePointer::from(KEY.to_owned())).unwrap();
    assert_eq!(Site::target(Some(&profile), &empty).unwrap(), root());
    assert_eq!(
        Site::target(Some(&format!("nostr:{NPUB}")), &empty).unwrap(),
        root()
    );
    let prefix = manifest::encode_pubkey_base36(KEY).unwrap();
    assert_eq!(
        Site::from_host(&format!("{prefix}.local.dev")).unwrap(),
        root()
    );
    for name in ["blog", "my-site-name", "root", "-0123456789ab"] {
        let config = Config {
            id: Some(name.into()),
            bunker_pubkey: Some(KEY.into()),
            ..Config::default()
        };
        let expected = Site::target(None, &config).unwrap();
        let addr = manifest::naddr(KEY, name).unwrap();
        let pointer = Site::target(Some(&addr), &empty).unwrap();
        assert_eq!(pointer, expected);
        assert_eq!(pointer.address(), format!("35128:{KEY}:{name}"));
        assert_ne!(pointer.cache_path(), root().cache_path());
        assert_eq!(pointer.label().unwrap(), format!("{prefix}{name}"));
        assert_eq!(
            Site::from_host(&format!("{prefix}{name}.localhost")).unwrap(),
            expected
        );
    }
    for name in ["blog-", "toolongidentif", "Blog", "my_site", "🚫"] {
        assert!(Site::from_host(&format!("{prefix}{name}.localhost")).is_none());
    }
    for host in [
        "localhost",
        "npub1invalid.localhost",
        "blog.npub1abc.localhost",
        &format!("!!{}.local.dev", &prefix[2..]),
    ] {
        assert!(Site::from_host(host).is_none());
    }
    for value in [
        "",
        "invalid",
        "naddr1invalid",
        "npub1invalid",
        "nsec1secret",
    ] {
        let error = Site::target(Some(value), &empty).unwrap_err().to_string();
        assert!(!error.contains("nsec1secret"));
    }
    let bad_config = Config {
        bunker_pubkey: Some("invalid".into()),
        ..empty
    };
    assert!(Site::target(None, &bad_config).is_err());
}

#[test]
fn endpoint_logs_never_expose_credentials_or_terminal_escapes() {
    assert_eq!(
        ui::display_urls(&[
            "wss://relay.example#secret".into(),
            "https://user:pass@server.example/path?token=hidden".into(),
        ]),
        "wss://relay.example, [redacted URL]"
    );
    assert_eq!(
        ui::display_url("https://server.example/path?token=hidden"),
        "https://server.example/path"
    );
    assert_eq!(
        ui::display_url("wss://user:pass@relay.example"),
        "[redacted URL]"
    );
    assert_eq!(
        ui::display_url("http://server.example#secret"),
        "http://server.example"
    );
    assert!(!ui::display_url("http://server.example/\x1b[0m").contains('\x1b'));
    assert!(!root().short_address().contains(KEY));
}

#[test]
fn pages_escape_untrusted_input_and_inject_in_the_right_place() {
    for (bytes, result) in [
        (0, "0 B"),
        (1, "1 B"),
        (1023, "1023 B"),
        (1024, "1 KB"),
        (1025, "1 KB"),
        (1536, "1.5 KB"),
        (1048575, "1024 KB"),
        (1048576, "1 MB"),
        (1073741824, "1 GB"),
        (1099511627776, "1024 GB"),
    ] {
        assert_eq!(pages::size(bytes), result);
    }
    let mut site = root();
    let profile = json!({"display_name": "<b>'&\"", "picture":"x\" onload=\"bad"});
    let page = pages::status(&site, Some(&profile), true);
    assert!(page.contains("&lt;b&gt;&#039;&amp;&quot;"));
    assert!(!page.contains("\" onload="));
    assert!(page.contains("root site"));
    let legacy = json!({"displayName":"Legacy","image":"https://img.example/picture"});
    let legacy_page = pages::status(&site, Some(&legacy), false);
    assert!(legacy_page.contains("Legacy") && legacy_page.contains("https://img.example/picture"));
    site.name = "blog".into();
    let page = pages::status(&site, None, false);
    assert!(page.contains("blog") && page.contains("📭") && page.contains("No Content"));
    let listing = pages::listing(
        &site,
        &[
            entry("//other.invalid/<tag>.txt", b"a"),
            entry("a #b?", b""),
        ],
    );
    assert!(listing.contains(r#"href="/other.invalid/%3Ctag%3E.txt""#));
    assert!(listing.contains("a%20%23b%3F") && listing.contains("unknown"));
    assert!(pages::not_found("/<script>").contains("/&lt;script&gt;"));
    for input in ["<body>h</body></html>", "<html>h</html>", "h"] {
        let result = pages::inject(input.as_bytes(), &site, "/</script>");
        assert!(result.contains(r#"const currentPath = "/\u003c/script>""#));
        assert_eq!(result.matches("</script>").count(), 1);
        assert!(result.contains("setInterval(checkForUpdates, 5000)"));
        assert!(result.contains("h\n<script>"));
    }
}

#[test]
fn byte_ranges_accept_suffixes_and_clamp_the_last_byte() {
    for (header, expected) in [
        ("bytes=2-4", Some((2, 4))),
        ("bytes=4-80", Some((4, 9))),
        ("bytes=3-", Some((3, 9))),
        ("bytes=-3", Some((7, 9))),
        ("bytes=-30", Some((0, 9))),
        ("bytes=-0", Some((10, 9))),
        ("bytes=8-5", Some((8, 5))),
        ("bytes=10-", Some((10, 9))),
        ("bytes=-", None),
        ("bytes=4", None),
        ("bytes=x-5", None),
        ("bytes=3-4,5-6", None),
        ("invalid", None),
    ] {
        assert_eq!(byte_range(header, 10), expected);
    }
    assert_eq!(byte_range("bytes=0-1", 0), None);
}

#[test]
fn ports_reject_bad_numeric_values_before_starting_a_server() {
    for (command, default) in [("run", 6798), ("serve", 8080)] {
        let args = Args::parse_from([command]).unwrap();
        assert_eq!(port_for(&args).unwrap(), default);
        assert_eq!(port_for(&args.with("port", "0")).unwrap(), default);
        assert_eq!(port_for(&args.with("port", "65535")).unwrap(), 65535);
        for invalid in [
            "-1",
            "0.1",
            "65000.5",
            "65536",
            "99999999999999999999999",
            "abc",
            "NaN",
            "",
        ] {
            let error = port_for(&args.with("port", invalid)).unwrap_err();
            assert_eq!(error.to_string(), "Invalid port number");
        }
    }
}

#[tokio::test]
async fn explicitly_disabled_defaults_require_configured_endpoints() {
    // Limit the environment overrides to this process. Other tests may be
    // building resolver settings at the same time.
    const CHILD: &str = "NSYTE_TEST_GATEWAY_NO_DEFAULTS";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "gateway::tests::explicitly_disabled_defaults_require_configured_endpoints",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("NSYTE_BROADCAST_RELAYS", "")
            .env("NSYTE_DEFAULT_SERVERS", "")
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let args = Args::parse_from(["run", "--no-cache", "--no-open"]).unwrap();
    let mut config = Config::default();
    let missing_relays = Options::new(&args, &config, 6798).await.err().unwrap();
    assert!(
        missing_relays
            .to_string()
            .starts_with("No file relays available")
    );
    config.relays.push("ws://localhost:9000".into());
    let missing_servers = Options::new(&args, &config, 6798).await.err().unwrap();
    assert!(
        missing_servers
            .to_string()
            .starts_with("No blossom servers available")
    );
    config.servers.push("http://localhost:7000".into());
    let options = Options::new(&args, &config, 6798).await.unwrap();
    assert_eq!(options.relays, config.relays);
    assert_eq!(options.servers, config.servers);
}

#[tokio::test]
async fn fallback_flags_only_extend_the_requested_endpoint_list() {
    let configured = Config {
        relays: vec!["ws://localhost:9000".into()],
        servers: vec!["http://localhost:7000".into()],
        ..Config::default()
    };
    let args = Args::parse_from(["run", "--no-cache", "--use-fallback-relays"]).unwrap();
    let relay_only = Options::new(&args, &configured, 6798).await.unwrap();
    assert_eq!(relay_only.servers, configured.servers);
    assert_eq!(relay_only.fallback_relays, relay_only.relays);
    assert!(relay_only.relays.starts_with(&configured.relays));

    let args = Args::parse_from(["run", "--no-cache", "--use-fallback-servers"]).unwrap();
    let server_only = Options::new(&args, &configured, 6798).await.unwrap();
    assert_eq!(server_only.relays, configured.relays);
    assert!(server_only.fallback_relays.is_empty());
    assert!(server_only.servers.starts_with(&configured.servers));
    for server in default_servers() {
        assert!(server_only.servers.contains(&server));
    }
}

#[tokio::test]
async fn startup_respects_defaults_overrides_and_command_errors() {
    let dir = tempdir().unwrap();
    let args = Args::parse_from([
        "rn",
        "--no-open",
        "--no-cache",
        "--relays",
        "ws://localhost:9000",
    ])
    .unwrap()
    .with("no-config", "true");
    let config = Config {
        servers: vec!["http://localhost:7000".into()],
        ..Config::default()
    };
    let invalid = Args::parse_from(["run", "invalid"])
        .unwrap()
        .with("no-config", "true");
    let error = run(&invalid).await.unwrap_err();
    assert_eq!(error.downcast_ref::<crate::Exit>().unwrap().0, 1);
    let opts = Options::new(&args, &config, 6798).await.unwrap();
    assert!(opts.cache.is_none());
    assert!(opts.fallback_relays.is_empty());
    assert_eq!(opts.servers, config.servers);
    let custom = args
        .with("no-cache", "false")
        .with("cache-dir", dir.path().to_str().unwrap())
        .with("use-fallbacks", "true");
    let opts = Options::new(&custom, &config, 3000).await.unwrap();
    assert_eq!(opts.cache.unwrap(), dir.path().canonicalize().unwrap());
    assert!(opts.redirect.ends_with(".localhost:3000"));
    assert_eq!(opts.fallback_relays, opts.relays);
    assert!(opts.servers.contains(&config.servers[0]));
    let defaults = Options::new(&args.with("relays", ""), &Config::default(), 6798)
        .await
        .unwrap();
    assert!(!defaults.servers.is_empty() && !defaults.relays.is_empty());
    assert!(cache_directory(None, "windows").0.ends_with("nsyte"));
    assert_eq!(
        cache_directory(Some(""), "linux"),
        (PathBuf::from("/tmp/nsyte"), "default ")
    );
    assert!(file_relays(Some(String::new())).is_empty());
    assert_eq!(file_relays(None), FILE_RELAYS);
    let command = browser_command("cmd", "http://localhost:3000");
    assert_eq!(
        command.as_std().get_args().collect::<Vec<_>>(),
        ["/c", "start", "", "http://localhost:3000"]
    );
    let bad_path = dir.path().join("not-dir");
    fs::write(&bad_path, b"x").await.unwrap();
    assert!(
        Options::new(
            &custom.with("cache-dir", bad_path.to_str().unwrap()),
            &config,
            3000
        )
        .await
        .is_err()
    );
    let preview = Args::parse_from(["srv", "-d", dir.path().to_str().unwrap()]).unwrap();
    assert!(
        run(&preview
            .with("port", "0")
            .with("dir", bad_path.to_str().unwrap()))
        .await
        .is_err()
    );
    assert!(run(&args.with("port", "65536")).await.is_err());
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    assert!(run(&preview.with("port", &port)).await.is_err());
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    for (command, listener) in [(&args, held), (&preview, second)] {
        let router = app(command, listener.local_addr().unwrap().port())
            .await
            .unwrap();
        start(command, listener, router, std::future::ready(()))
            .await
            .unwrap();
    }
    assert_eq!(browser_commands("macos"), ["open"]);
    assert_eq!(browser_commands("windows"), ["cmd"]);
    assert!(browser_commands("linux").contains(&"firefox"));
    open_browser("http://localhost", browser_commands("unsupported")).await;
    #[cfg(unix)]
    {
        open_browser("test", &["/usr/bin/true"]).await;
        open_browser("test", &["/usr/bin/false", "/usr/bin/true"]).await;
    }
}

#[tokio::test]
async fn preview_directory_index_streaming_ranges_and_cache_validators() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).await.unwrap();
    fs::create_dir(root.join("assets")).await.unwrap();
    fs::write(root.join("docs/index.html"), "<h1>Preview</h1>")
        .await
        .unwrap();
    fs::write(root.join("assets/hello #&.txt"), "world")
        .await
        .unwrap();
    fs::write(root.join(".secret"), "secret").await.unwrap();
    fs::write(root.join("empty.txt"), "").await.unwrap();
    let data: Vec<u8> = (0..=255).cycle().take(250_000).collect();
    fs::write(root.join("large.bin"), &data).await.unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join(".secret"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(root.join(".secret"), root.join("assets/index.html")).unwrap();
    }
    let app = local::router(root.to_str().unwrap(), 8080).await.unwrap();
    let server = Server::start(app).await;
    let listing = server.get("/").send().await.unwrap().text().await.unwrap();
    assert!(
        listing.contains("Index of ")
            && listing.contains("docs/")
            && !listing.contains(".secret")
            && !listing.contains("link.txt")
    );
    let listing = server
        .get("/assets/")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(listing.contains("hello %23&amp;.txt") || listing.contains("hello%20%23&amp;.txt"));
    assert!(listing.contains("href=\"..\""));
    assert_eq!(
        server
            .get("/assets/hello%20%23%26.txt")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "world"
    );
    let index = server.get("/docs/").send().await.unwrap();
    assert_eq!(index.headers()["content-type"], "text/html; charset=UTF-8");
    assert_eq!(index.text().await.unwrap(), "<h1>Preview</h1>");
    for (from, to) in [
        ("/docs?x=3", "/docs/?x=3"),
        ("/docs////", "/docs/"),
        ("/docs//index.html?x=3", "/docs/index.html?x=3"),
        ("///", "/"),
        ("/large.bin/", "/large.bin"),
    ] {
        let reply = server.get(from).send().await.unwrap();
        assert_eq!(reply.status(), 301);
        assert_eq!(reply.headers()["location"], format!("{}{to}", server.url));
    }
    for path in [
        "/missing",
        "/.secret",
        "/%2Esecret",
        "/link.txt",
        "/assets/index.html",
        "/dir%2F..%2F.secret",
        "/%5Csecret",
        "/C%3A/secret",
    ] {
        assert_eq!(
            server.get(path).send().await.unwrap().status(),
            404,
            "{path}"
        );
    }
    assert_eq!(server.get("/%FF").send().await.unwrap().status(), 400);
    assert_eq!(
        server
            .client
            .post(&server.url)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );

    let file = server.get("/large.bin").send().await.unwrap();
    assert_eq!(file.status(), 200);
    assert_eq!(file.headers()["accept-ranges"], "bytes");
    let etag = file.headers()["etag"].clone();
    let modified = file.headers()["last-modified"].clone();
    assert_eq!(file.bytes().await.unwrap().as_ref(), data);
    for (key, value) in [
        ("if-none-match", etag),
        ("if-none-match", "*".parse().unwrap()),
        ("if-modified-since", modified),
    ] {
        let reply = server
            .get("/large.bin")
            .header(key, value)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), 304);
        assert!(reply.bytes().await.unwrap().is_empty());
    }
    let partial = server
        .get("/large.bin")
        .header("range", "bytes=16-19")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 206);
    assert_eq!(partial.headers()["content-range"], "bytes 16-19/250000");
    assert_eq!(partial.headers()["content-length"], "4");
    assert_eq!(partial.bytes().await.unwrap().as_ref(), &data[16..20]);
    let invalid = server
        .get("/large.bin")
        .header("range", "bytes=500000-")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 416);
    assert_eq!(invalid.headers()["content-range"], "bytes */250000");
    assert_eq!(
        server
            .get("/empty.txt")
            .header("range", "bytes=5-")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn resolver_redirects_validate_hosts_queries_and_missing_assets() {
    let server = Server::start(remote::router(options(vec![], vec![], None))).await;
    for host in ["localhost", "127.0.0.1:1234", "0.0.0.0"] {
        let response = server
            .get("/a%20b?x=1&y=two")
            .header("host", host)
            .send()
            .await
            .unwrap();
        check_security(&response);
        assert_eq!(response.status(), 302);
        assert_eq!(
            response.headers()["location"],
            format!("http://{NPUB}.localhost:6798/a%20b?x=1&y=two")
        );
        assert_eq!(response.headers()["cache-control"], "no-cache");
    }
    for host in ["npub1bad.localhost", "bad.localhost"] {
        let response = server.get("/").header("host", host).send().await.unwrap();
        check_security(&response);
        assert_eq!(response.status(), 400);
        assert!(response.text().await.unwrap().contains("NIP-5A"));
    }
    let target = root();
    let endpoint = "/_nsyte/check-updates";
    let missing = server.site(&target, endpoint).send().await.unwrap();
    assert_eq!(missing.status(), 400);
    assert_eq!(
        missing.json::<Value>().await.unwrap(),
        json!({"error":"Missing path parameter"})
    );
    let check = server
        .site(&target, &format!("{endpoint}?path=%2F&other=x&since=bad"))
        .send()
        .await
        .unwrap();
    assert_eq!(check.headers()["cache-control"], "no-cache");
    assert_eq!(
        check.json::<Value>().await.unwrap(),
        json!({"hasUpdate":false,"timestamp":0})
    );
    assert_eq!(
        server.site(&target, "/%FF").send().await.unwrap().status(),
        400
    );
    let response = server.site(&target, "/not-cached.js").send().await.unwrap();
    assert_eq!(response.status(), 404);
    assert_eq!(response.text().await.unwrap(), "File not found");
}

#[tokio::test]
async fn named_site_with_signed_manifest_and_compressed_variants_roundtrips_over_http() {
    let dir = tempdir().unwrap();
    let signer = PrivateKeySigner::new();
    let home = b"<body>Plain</body>";
    let br = compressed(b"<body>Brotli</body>", true);
    let gz = compressed(b"<body>Gzip</body>", false);
    let bad = b"definitely not compressed";
    let custom404 = compressed(b"<body>Missing</body>", true);
    let css = b"body{}";
    let (blossom, requests) = mirror(&[home, &br, &gz, bad, &custom404, css]).await;
    let files = vec![
        entry("index.html", home),
        entry("/index.html.br", &br),
        entry("/index.html.gz", &gz),
        entry("docs/index.htm.br", bad),
        entry("/docs/index.htm.gz", &gz),
        entry("/404.html.br", &custom404),
        entry("404.html", home),
        entry("main.css", css),
        entry("missing.bin", b"not on any mirror"),
        FileEntry {
            path: "/unsafe.txt".into(),
            sha256: "../secret".into(),
            ..FileEntry::default()
        },
        FileEntry {
            path: "/uppercase.txt".into(),
            sha256: "A".repeat(64),
            ..FileEntry::default()
        },
        FileEntry {
            path: "/nonhex.txt".into(),
            sha256: "z".repeat(64),
            ..FileEntry::default()
        },
    ];
    let manifest = event(&signer, "blog", 1, &files, &[&blossom.url]).await;
    let site = author(&manifest);
    let relay = MockRelay::start(vec![manifest.clone()]).await;
    let options = options(
        relay.relays(),
        vec!["http://127.0.0.1:1".into()],
        Some(dir.path().into()),
    );
    let server = Server::start(remote::router(options)).await;
    let loading = server.site(&site, "/").send().await.unwrap();
    check_security(&loading);
    assert_eq!(loading.status(), 200);
    assert_eq!(loading.headers()["refresh"], "2");
    assert!(
        loading
            .text()
            .await
            .unwrap()
            .contains("Connecting to nostr relays")
    );
    let reply = server.ready(&site, "/").await;
    check_security(&reply);
    assert_eq!(reply.status(), 200);
    assert_eq!(reply.headers()["content-type"], "text/html; charset=UTF-8");
    assert_eq!(reply.headers()["cache-control"], "public, max-age=3600");
    let etag = reply.headers()["etag"].clone();
    assert_eq!(etag, format!("\"{}\"", files[0].sha256));
    let len = reply.content_length().unwrap();
    let html = reply.text().await.unwrap();
    assert_eq!(len as usize, html.len());
    assert!(
        html.contains("Plain")
            && html.contains("check-updates")
            && html.ends_with("</script></body>")
    );
    for condition in [etag.to_str().unwrap(), "*"] {
        let cached = server
            .site(&site, "/")
            .header("if-none-match", condition)
            .send()
            .await
            .unwrap();
        check_security(&cached);
        assert_eq!(cached.status(), 304);
        assert_eq!(cached.headers()["etag"], etag);
        assert!(cached.bytes().await.unwrap().is_empty());
    }
    for (path, enc, expected) in [
        ("/", "gzip, br", "Brotli"),
        ("/index.html", "br;q=0, gzip", "Gzip"),
        ("/docs", "br, gzip", "Gzip"),
        ("/docs/", "gzip", "Gzip"),
        ("/index.html", "identity", "Plain"),
    ] {
        let reply = server
            .site(&site, path)
            .header("accept-encoding", enc)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), 200, "{path} {enc}");
        assert!(!reply.headers().contains_key("content-encoding"));
        assert!(reply.text().await.unwrap().contains(expected));
    }
    // A literal compressed filename is a raw download, not HTML to rewrite.
    let raw = server.site(&site, "/index.html.br").send().await.unwrap();
    assert_eq!(raw.bytes().await.unwrap().as_ref(), br);
    let missing = server
        .site(&site, "/unknown")
        .header("accept-encoding", "br")
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    assert_eq!(missing.text().await.unwrap(), "<body>Missing</body>");
    let explicit = server.site(&site, "/404.html").send().await.unwrap();
    assert_eq!(explicit.status(), 200);
    assert!(explicit.text().await.unwrap().contains("Plain"));
    let partial = server
        .site(&site, "/main.css")
        .header("range", "bytes=1-3")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 206);
    assert_eq!(partial.headers()["content-type"], "text/css; charset=UTF-8");
    assert_eq!(partial.headers()["content-range"], "bytes 1-3/6");
    assert_eq!(partial.text().await.unwrap(), "ody");
    let invalid = server
        .site(&site, "/main.css")
        .header("range", "bytes=7-")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 416);
    assert_eq!(invalid.headers()["content-range"], "bytes */6");
    for path in [
        "/missing.bin",
        "/unsafe.txt",
        "/uppercase.txt",
        "/nonhex.txt",
    ] {
        let response = server.site(&site, path).send().await.unwrap();
        check_security(&response);
        assert_eq!(response.status(), 500);
        assert_eq!(
            response.text().await.unwrap(),
            "Failed to download file from any server"
        );
    }
    assert_eq!(requests.load(Ordering::SeqCst), 7);
    let path = dir.path().join(site.cache_path());
    assert_eq!(
        serde_json::from_slice::<Event>(&fs::read(path.join("manifest.json")).await.unwrap())
            .unwrap(),
        manifest
    );
    assert_eq!(fs::read(path.join(&files[1].sha256)).await.unwrap(), br);
    assert_eq!(
        fs::read(path.join(format!("{}-decompressed", files[1].sha256)))
            .await
            .unwrap(),
        b"<body>Brotli</body>"
    );
    assert!(
        relay
            .frames()
            .iter()
            .any(|frame| frame[2]["#d"][0] == "blog" && frame[2]["kinds"][0] == 35128)
    );
    relay::close().await;
}

#[tokio::test]
async fn disk_cache_survives_restart_but_rejects_tampering_and_cross_site_entries() {
    let dir = tempdir().unwrap();
    let signer = PrivateKeySigner::new();
    let body = b"<body>Original</body>";
    let gz = compressed(body, false);
    let home = entry("index.html.gz", &gz);
    let event = event(&signer, "", 10, std::slice::from_ref(&home), &[]).await;
    let site = author(&event);
    let disk = cache::Cache::new(Some(dir.path().into()));
    assert!(disk.load_manifest(&site).await.is_none());
    let path = dir.path().join(site.cache_path());
    fs::create_dir_all(&path).await.unwrap();
    let manifest = path.join("manifest.json");
    for invalid in [
        b"bad json".as_slice(),
        br#"{"files":[]}"#,
        br#"{"tags":[]}"#,
    ] {
        fs::write(&manifest, invalid).await.unwrap();
        assert!(disk.load_manifest(&site).await.is_none());
    }
    let mut forged = event.clone();
    forged.content = "edited".into();
    disk.save_manifest(&site, &forged).await;
    assert!(disk.load_manifest(&site).await.is_none());
    disk.save_manifest(&root(), &event).await;
    assert!(disk.load_manifest(&root()).await.is_none());
    disk.save_manifest(&site, &event).await;
    assert_eq!(disk.load_manifest(&site).await, Some(event));
    fs::write(path.join(&home.sha256), &gz).await.unwrap();
    let sidecar = path.join(format!("{}-decompressed", home.sha256));
    fs::write(&sidecar, "tampered").await.unwrap();
    let server = Server::start(remote::router(options(
        vec![],
        vec![],
        Some(dir.path().into()),
    )))
    .await;
    let response = server
        .site(&site, "/")
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.headers().contains_key("refresh"));
    assert!(response.text().await.unwrap().contains("Original"));
    assert_eq!(fs::read(&sidecar).await.unwrap(), body);
    fs::write(path.join(&home.sha256), "corrupted raw data")
        .await
        .unwrap();
    let server = Server::start(remote::router(options(
        vec![],
        vec![],
        Some(dir.path().into()),
    )))
    .await;
    let response = server
        .site(&site, "/")
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 500);
    #[cfg(unix)]
    {
        fs::remove_file(&manifest).await.unwrap();
        std::os::unix::fs::symlink(&sidecar, &manifest).unwrap();
        assert!(disk.load_manifest(&site).await.is_none());
        let target = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &target).unwrap();
        let args = Args::parse_from(["run"])
            .unwrap()
            .with("cache-dir", target.to_str().unwrap());
        assert!(Options::new(&args, &Config::default(), 6798).await.is_err());
    }
    relay::close().await;
}

#[tokio::test]
async fn verified_mirror_failover_and_in_flight_requests_share_one_transfer() {
    let payload = b"static file";
    let (mirror, count) = mirror(&[payload]).await;
    let mismatch = Server::start(Router::new().fallback(|| async { "corrupt data" })).await;
    let servers = vec![
        "file://invalid".into(),
        mismatch.url.clone(),
        mirror.url.clone(),
    ];
    let cache = cache::Cache::new(None);
    let file = entry("/static.txt", payload);
    let site = root();
    let request = || cache.blob(&site, &file, cache::Encoding::Raw, &servers, &[]);
    let (a, b, c) = tokio::join!(request(), request(), request());
    for bytes in [a, b, c] {
        assert_eq!(bytes.unwrap().as_ref(), payload);
    }
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let gzip = cache
        .blob(&site, &file, cache::Encoding::Gzip, &servers, &[])
        .await;
    assert!(gzip.is_none());
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn kind_10063_is_used_before_configured_mirrors_and_missing_files_are_safe() {
    let (blossom, requests) = mirror(&[b"ordinary content"]).await;
    let signer = PrivateKeySigner::new();
    let event = event(
        &signer,
        "",
        10,
        &[entry("a & b.txt", b"ordinary content")],
        &[],
    )
    .await;
    let site = author(&event);
    let servers = signed(
        &signer,
        10063,
        1,
        vec![vec!["server".into(), blossom.url.clone()]],
    )
    .await;
    let relay = MockRelay::start(vec![event, servers]).await;
    relay::query(&relay.relays(), json!({"kinds":[10063]}))
        .await
        .unwrap();
    let server = Server::start(remote::router(options(
        relay.relays(),
        vec!["http://127.0.0.1:1".into()],
        None,
    )))
    .await;
    let listing = server.ready(&site, "/").await.text().await.unwrap();
    assert!(listing.contains("a%20&amp;%20b.txt") && listing.contains("Files:</strong> 1"));
    let file = server.site(&site, "/a%20%26%20b.txt").send().await.unwrap();
    assert_eq!(file.text().await.unwrap(), "ordinary content");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let missing_page = server.site(&site, "/unknown.htm").send().await.unwrap();
    assert_eq!(missing_page.status(), 404);
    assert_eq!(missing_page.headers()["content-type"], "text/html");
    assert!(missing_page.text().await.unwrap().contains("/unknown.htm"));
    let plain = server.site(&site, "/unknown.png").send().await.unwrap();
    assert_eq!(plain.status(), 404);
    assert_eq!(plain.text().await.unwrap(), "File not found: /unknown.png");
    let html = server
        .site(&site, "/%3Cscript%3E.png")
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(html.status(), 404);
    let html = html.text().await.unwrap();
    assert!(html.contains("404 - Not Found") && html.contains("&lt;script&gt;"));
    assert!(!html.contains("<script>"));
    relay::close().await;
}

#[tokio::test]
async fn empty_manifest_transitions_to_content_and_notifies_the_browser() {
    let signer = PrivateKeySigner::new();
    let initial = event(&signer, "", 10, &[], &[]).await;
    let site = author(&initial);
    let (blossom, _) = mirror(&[b"first page", b"second page"]).await;
    let primary = MockRelay::start(vec![]).await;
    let fallback = MockRelay::start(vec![initial.clone()]).await;
    let metadata = MockRelay::start(vec![initial]).await;
    let mut config = options(primary.relays(), vec![blossom.url.clone()], None);
    config.fallback_relays = fallback.relays();
    config.profile_relays = metadata.relays();
    let server = Server::start(remote::router(config)).await;
    let empty = server.ready(&site, "/").await;
    assert_eq!(empty.status(), 200);
    assert!(
        empty
            .text()
            .await
            .unwrap()
            .contains("currently has no content")
    );
    assert!(!fallback.frames().is_empty() && !metadata.frames().is_empty());
    let first = event(&signer, "", 11, &[entry("index.html", b"first page")], &[]).await;
    let second = event(&signer, "", 12, &[entry("index.html", b"second page")], &[]).await;
    let mut previous = 0;
    for (manifest, expected) in [(first, "first page"), (second, "second page")] {
        primary.replace(vec![manifest]);
        let timestamp = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let check = server
                    .site(
                        &site,
                        &format!("/_nsyte/check-updates?path=%2F&since={previous}"),
                    )
                    .send()
                    .await
                    .unwrap();
                let status: Value = check.json().await.unwrap();
                if status["hasUpdate"] == true {
                    break status["timestamp"].as_u64().unwrap();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(timestamp > previous);
        // Only the injected polling endpoint has been called since deployment.
        let body = server
            .site(&site, "/")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(body.contains(expected));
        previous = timestamp;
        let check = server
            .site(
                &site,
                &format!("/_nsyte/check-updates?path=%2F&since={previous}"),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(check.json::<Value>().await.unwrap()["hasUpdate"], false);
    }
    relay::close().await;
}
