//! Exercise the real deploy path with ephemeral keys, a loopback NIP-01
//! relay and two independent in-memory Blossom stores.

use super::*;
use super::{context::Project, display::Report, upload::FileResult};
use crate::{
    Event, auth,
    blossom::UploadResult,
    relay::mock::MockRelay,
    ui::{ProgressData, ProgressRenderer, ServerProgress},
};
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::tempdir;
use tokio::{net::TcpListener, task::JoinHandle};

fn args() -> Args {
    let mut args = Args::default();
    args.command = "deploy".into();
    args
}

fn fixture(path: &str, data: &[u8]) -> FileEntry {
    FileEntry {
        path: path.into(),
        sha256: files::hash(data),
        content_type: files::content_type(path),
        size: data.len() as u64,
    }
}

fn config() -> Config {
    Config {
        relays: vec!["ws://127.0.0.1:1/".into()],
        servers: vec!["http://127.0.0.1:1".into()],
        gateway_hostnames: vec!["gateway.test".into()],
        ..Config::default()
    }
}

fn secret() -> String {
    nostr::Keys::generate().secret_key().to_secret_hex()
}

async fn deploy(args: &Args) -> Deployment<'_> {
    let signer = auth::from_secret(&secret()).await.unwrap();
    let config = config();
    Deployment {
        args,
        signer,
        relays: config.relays.clone(),
        config,
        status: StatusDisplay::new(),
        select: None,
    }
}

#[test]
fn repository_sources_do_not_disclose_git_credentials() {
    for (remote, expected) in [
        (
            "git@code.example:me/app.git",
            Some("https://code.example/me/app"),
        ),
        (
            "https://code.example/me/site.git",
            Some("https://code.example/me/site"),
        ),
        (
            "http://private:password@code.example/app.git?token=hidden#top",
            Some("http://code.example/app.git"),
        ),
        ("file:///tmp/site", None),
        ("git@code.example:", None),
        ("git@code.example", None),
        ("", None),
    ] {
        assert_eq!(source_url(remote).as_deref(), expected);
    }
}

#[tokio::test]
async fn source_detection_is_optional_when_git_is_unavailable() {
    let dir = tempdir().unwrap();
    let missing_git = tokio::process::Command::new(dir.path().join("no-such-git"));
    assert_eq!(detect_source(missing_git).await, None);
    // Some emulators start a child that reports a missing executable via
    // its exit code. Also exercise a command that fails before spawning.
    let invalid_git = tokio::process::Command::new("git\0");
    assert_eq!(detect_source(invalid_git).await, None);
}

#[cfg(unix)]
#[tokio::test]
async fn source_detection_accepts_only_successful_git_origin_lookups() {
    // Use a child process with a controlled response. Do not depend on the
    // checkout's remotes or change PATH for other tests running in parallel.
    for (response, expected) in [
        (
            "git@code.example:me/app.git\n",
            Some("https://code.example/me/app"),
        ),
        (
            "https://user:pass@code.example/me/app.git\n",
            Some("https://code.example/me/app"),
        ),
        (r"https://code.example/invalid\0377", None),
        ("", None),
    ] {
        let mut git = tokio::process::Command::new("sh");
        git.args([
            "-c",
            r#"test "$*" = "remote get-url origin" && printf '%b' "$ORIGIN""#,
            "git",
        ])
        .env("ORIGIN", response);
        assert_eq!(detect_source(git).await.as_deref(), expected);
    }
    let mut failed = tokio::process::Command::new("sh");
    failed.args(["-c", "echo https://ignored.example; exit 1", "git"]);
    assert_eq!(detect_source(failed).await, None);
}

#[test]
fn exit_status_accounts_for_uploads_signing_and_relay_rejections() {
    let outcome = |required, uploaded, published| {
        PhaseResult {
            required,
            uploaded,
            published,
        }
        .finish()
    };
    assert!(outcome(0, 0, None).is_ok());
    assert!(outcome(3, 3, Some(Ok(true))).is_ok());
    assert!(outcome(3, 1, Some(Ok(true))).is_ok());
    for result in [
        outcome(3, 0, None),
        outcome(2, 0, Some(Ok(true))),
        outcome(0, 0, Some(Ok(false))),
        outcome(1, 1, Some(Err(anyhow::anyhow!("signer rejected")))),
    ] {
        assert_eq!(result.unwrap_err().downcast::<Exit>().unwrap().0, 1);
    }
}

#[tokio::test]
async fn non_interactive_validation_reports_the_missing_input() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("project.json");
    let base = args()
        .with("non-interactive", "true")
        .with("config", path.to_str().unwrap());
    let server = base.with("servers", "http://127.0.0.1:1");
    let targets = server.with("relays", "ws://127.0.0.1:1");
    let cli = base.with("no-config", "true").with("sec", "preview");
    let both = cli
        .with("servers", "http://127.0.0.1:1")
        .with("relays", "ws://127.0.0.1:1");
    for (input, message) in [
        (base.clone(), "Missing servers"),
        (server, "Missing relays"),
        (targets, "Missing signing key"),
        (base.with("no-config", "true"), "--no-config requires --sec"),
        (cli.clone(), "Servers configuration is missing or empty"),
        (
            cli.with("servers", "http://127.0.0.1:1"),
            "Relays configuration is missing or empty",
        ),
        (
            both.with("name", "Test_App"),
            "Use \"--name test-app\" instead.",
        ),
        (
            both.with("relays", "ws://bad host"),
            "Deploy command failed: Invalid relay URL",
        ),
        (base.with("relays", "bad host"), "Missing servers"),
        (
            base.with("no-config", "true").with("relays", "bad host"),
            "Deploy command failed: Invalid relay URL",
        ),
    ] {
        let error = Project::load(&input).await.err().unwrap();
        assert!(error.to_string().contains(message), "{error}");
    }
    fs::write(&path, "{").unwrap();
    assert!(
        Project::load(&base)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("Deploy command failed: Invalid JSON in configuration file")
    );
    let mut malformed = base.clone();
    malformed
        .positional
        .push(dir.path().to_str().unwrap().to_owned());
    assert!(run(&malformed).await.unwrap_err().is::<Exit>());
    assert!(
        Project::load(&both).await.is_ok(),
        "--no-config bypasses an invalid project"
    );
    fs::write(&path,json!({"relays":["ws://127.0.0.1:1/"],"servers":["http://127.0.0.1:1"],"bunkerPubkey":"aa".repeat(32)}).to_string()).unwrap();
    let project = Project::load(&base).await.unwrap();
    assert_eq!(project.config.bunker_pubkey, Some("aa".repeat(32)));
    assert_eq!(project.config.gateway_hostnames, ["nsite.lol"]);
    let empty_flags = base.with("servers", "").with("relays", "");
    assert_eq!(
        Project::load(&empty_flags).await.unwrap().config,
        project.config
    );
    let explicit = json!({"relays": project.config.relays, "servers": project.config.servers, "gatewayHostnames":[]});
    fs::write(&path, explicit.to_string()).unwrap();
    let project = Project::load(&base.with("sec", "preview")).await.unwrap();
    assert!(project.config.gateway_hostnames.is_empty());
    assert!(
        run(&args())
            .await
            .unwrap_err()
            .to_string()
            .contains("Missing required argument")
    );
    let mut invalid = both;
    for (name, expected) in [("Bad.Site Name-", "Bad.Site Name"), ("---", "site")] {
        let mut malformed = invalid.with("name", name);
        malformed
            .positional
            .push(dir.path().to_str().unwrap().to_owned());
        let error = Project::load(&malformed).await.err().unwrap();
        assert!(
            error
                .to_string()
                .contains(&format!("Use \"--name {expected}\" instead."))
        );
        assert!(run(&malformed).await.unwrap_err().is::<Exit>());
    }
    let mut no_key = base.with("no-config", "true");
    no_key
        .positional
        .push(dir.path().to_str().unwrap().to_owned());
    assert!(run(&no_key).await.unwrap_err().is::<Exit>());
    invalid.positional.push("   ".into());
    assert!(
        run(&invalid)
            .await
            .unwrap_err()
            .to_string()
            .contains("Folder path cannot be empty")
    );
    invalid.positional = vec![dir.path().to_str().unwrap().to_owned()];
    assert!(run(&invalid).await.unwrap_err().is::<Exit>());
}

#[tokio::test]
async fn preview_uses_overrides_and_never_opens_signing_or_network_sessions() {
    let dir = tempdir().unwrap();
    let site = dir.path().join("dist");
    let output = dir.path().join("events");
    fs::create_dir(&site).unwrap();
    let html = "hello";
    fs::write(site.join("index.html"), html).unwrap();
    fs::write(site.join("style.css"), "html {}").unwrap();
    let path = dir.path().join("config.json");
    let configured = Config {
        id: Some("initial".into()),
        source: Some("https://git.example/app".into()),
        fallback: Some("missing".into()),
        title: Some("App".into()),
        profile: Some(json!({"name":"Example"})),
        publish_app_handler: true,
        ..config()
    };
    fs::write(&path, serde_json::to_string(&configured).unwrap()).unwrap();
    let mut input = args()
        .with("config", path.to_str().unwrap())
        .with("sec", "deliberately invalid preview secret")
        .with("servers", " http://127.0.0.1:2, ,http://127.0.0.1:2 ")
        .with("relays", " ws://127.0.0.1:2,ws://127.0.0.1:2 ")
        .with("name", "docs")
        .with("fallback", "index.html")
        .with("handler-kinds", "1,30023")
        .with("publish-profile", "true")
        .with("publish-relay-list", "true")
        .with("publish-server-list", "true")
        .with("dry-run", "true")
        .with("non-interactive", "true")
        .with("dry-run-output", output.to_str().unwrap())
        .with("dry-run-show-kinds", "35128,31990")
        .with("created-at", "1700000000");
    input.positional.push(site.to_str().unwrap().into());
    run(&input).await.unwrap();
    assert_eq!(fs::read_dir(&output).unwrap().count(), 5);
    let read = |file: &str| -> Value {
        serde_json::from_slice(&fs::read(output.join(file)).unwrap()).unwrap()
    };
    let event = read("manifest-35128.json");
    assert_eq!(event["created_at"], 1700000000u64);
    assert!(event.get("pubkey").is_none() && event.get("sig").is_none());
    let tags = event["tags"].as_array().unwrap();
    assert_eq!(tags.iter().filter(|tag| tag[0] == "server").count(), 2);
    for tag in [
        json!(["d", "docs"]),
        json!(["path", "/index.html", files::hash(html.as_bytes())]),
        json!(["path", "/404.html", files::hash(html.as_bytes())]),
        json!(["relay", "ws://127.0.0.1:2/"]),
        json!(["server", "http://127.0.0.1:2"]),
        json!(["source", "https://git.example/app"]),
    ] {
        assert!(tags.contains(&tag), "missing {tag} in {tags:?}");
    }
    assert_eq!(read("profile-0.json")["kind"], 0);
    assert_eq!(
        read("app-handler-31990.json")["tags"][0],
        json!(["d", "docs"])
    );
    assert_eq!(read("relay-list-10002.json")["kind"], 10002);
    assert_eq!(read("server-list-10063.json")["kind"], 10063);
    assert_eq!(crate::config::read(&path).unwrap().unwrap(), configured);
    let bad_output = input.with("dry-run-output", site.join("index.html").to_string_lossy());
    assert_eq!(
        run(&bad_output)
            .await
            .unwrap_err()
            .downcast::<Exit>()
            .unwrap()
            .0,
        1
    );
    assert_eq!(fs::read_to_string(site.join("index.html")).unwrap(), html);
    let root = Project::load(&input.with("name", "")).await.unwrap();
    assert_eq!(root.config.id, None);
    for options in [args(), args().with("non-interactive", "true")] {
        let events = preview(&options, &configured, &[fixture("/style.css", b"")]).unwrap();
        let paths = events[0]
            .tags
            .iter()
            .filter(|tag| tag[0] == "path")
            .map(|tag| tag[1].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            ["/style.css"],
            "a missing fallback cannot create an alias"
        );
    }
}

#[tokio::test]
async fn plans_keep_remote_removals_out_of_uploads_and_support_all_menu_actions() {
    let unchanged = fixture("/home.html", b"hello");
    let changed = fixture("/updated.js", b"changed");
    let remote = [
        fixture("///HOME.HTML", b"hello"),
        fixture("/updated.js", b"old"),
        fixture("/deleted", b"old"),
    ];
    let local = [unchanged.clone(), changed.clone()];
    let normal_args = args().with("non-interactive", "true");
    let mut normal = deploy(&normal_args).await;
    assert_eq!(
        normal.plan(&local, &remote).unwrap().unwrap().files,
        std::slice::from_ref(&changed)
    );
    assert!(normal.plan(&local, &local).is_err());
    let menu = normal.unchanged(Some(0), local.to_vec()).unwrap().unwrap();
    assert!(!menu.force);
    assert_eq!(menu.files, local);
    assert!(
        normal
            .unchanged(Some(1), local.to_vec())
            .unwrap()
            .unwrap()
            .force
    );
    assert!(normal.unchanged(Some(2), local.to_vec()).unwrap().is_none());
    normal.config.publish_app_handler = true;
    for choice in [None, Some(2)] {
        assert!(
            normal
                .unchanged(choice, local.to_vec())
                .unwrap()
                .unwrap()
                .files
                .is_empty()
        );
    }
    for (sync, force) in [(true, false), (false, true), (true, true)] {
        let mut flags = args();
        if sync {
            flags = flags.with("sync", "true");
        }
        if force {
            flags = flags.with("force", "true");
        }
        let state = deploy(&flags).await;
        let plan = state.plan(&local, &remote).unwrap().unwrap();
        assert_eq!(plan.files, [changed.clone(), unchanged.clone()]);
        assert_eq!(plan.force, force);
    }
}

#[derive(Default)]
struct Store {
    present: HashSet<String>,
    puts: Vec<(String, Event)>,
    heads: Vec<String>,
    current: usize,
    busiest: usize,
    transient_failure: bool,
    deny: HashSet<String>,
}

type Shared = Arc<Mutex<Store>>;

struct Server {
    url: String,
    state: Shared,
    task: JoinHandle<()>,
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Shared::default();
        let app = Router::new().fallback(blob).with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, state, task }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Store> {
        self.state.lock().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn blob(
    State(state): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> StatusCode {
    if method == Method::HEAD {
        let hash = uri.path().trim_start_matches('/');
        let mut store = state.lock().unwrap();
        store.heads.push(hash.into());
        return if store.present.contains(hash) {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
    }
    assert_eq!(method, Method::PUT);
    assert_eq!(uri.path(), "/upload");
    let token = headers["authorization"]
        .to_str()
        .unwrap()
        .strip_prefix("Nostr ")
        .unwrap();
    let signed: Event = serde_json::from_slice(&STANDARD.decode(token).unwrap()).unwrap();
    let hash = files::hash(&bytes);
    assert!(relay::verify(&signed));
    assert_eq!(signed.kind, 24242);
    assert_eq!(signed.tag("t"), Some("upload"));
    assert!(signed.values("x").contains(&hash));
    {
        let mut store = state.lock().unwrap();
        store.current += 1;
        store.busiest = store.busiest.max(store.current);
    }
    tokio::time::sleep(Duration::from_millis(8)).await;
    let mut store = state.lock().unwrap();
    store.current -= 1;
    store.puts.push((hash.clone(), signed));
    if store.deny.contains(&hash) {
        return StatusCode::FORBIDDEN;
    }
    if std::mem::take(&mut store.transient_failure) {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    store.present.insert(hash);
    StatusCode::OK
}

fn live(dir: &Path, relay: &MockRelay, servers: &[&Server]) -> Args {
    let hosts = servers
        .iter()
        .map(|server| server.url.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let mut args = args()
        .with("no-config", "true")
        .with("non-interactive", "true")
        .with("sec", secret())
        .with("servers", &hosts)
        .with("relays", relay.url())
        .with("created-at", "1700000000");
    args.positional.push(dir.to_str().unwrap().into());
    args
}

#[tokio::test]
async fn concurrent_upload_batches_are_reused_and_have_stable_manifest_order() {
    let dir = tempdir().unwrap();
    for index in 0..21 {
        fs::write(
            dir.path().join(format!("f{index:02}.txt")),
            format!("payload {index}"),
        )
        .unwrap();
    }
    let a = Server::start().await;
    let b = Server::start().await;
    let relay = MockRelay::start(vec![]).await;
    let args = live(dir.path(), &relay, &[&a, &b])
        .with("force", "true")
        .with("concurrency", "2")
        .with("use-fallback-servers", "true");
    run(&args).await.unwrap();
    let published = relay.published();
    assert_eq!(published.len(), 1);
    assert!(relay::verify(&published[0]));
    assert_eq!(published[0].kind, 15128);
    assert_eq!(published[0].created_at, 1700000000);
    assert_eq!(published[0].files().len(), 21);
    assert_eq!(
        published[0].values("server"),
        [a.url.clone(), b.url.clone()]
    );
    assert_eq!(published[0].values("relay"), relay.relays());
    assert!(relay.frames().iter().all(|frame| frame[0] != "REQ"));
    for (i, file) in published[0].files().iter().enumerate() {
        assert_eq!(file.path, format!("/f{i:02}.txt"));
    }
    let token_ids = |server: &Server| {
        let state = server.state();
        assert_eq!(state.busiest, 2);
        assert_eq!(state.puts.len(), 21);
        assert_eq!(state.heads.len(), 21, "force still verifies after upload");
        let ids = state
            .puts
            .iter()
            .map(|(_, event)| (event.id.clone(), event.values("x").len()))
            .collect::<HashMap<_, _>>();
        assert_eq!(ids.len(), 2);
        assert!(ids.values().any(|count| *count == 20));
        assert!(ids.values().any(|count| *count == 1));
        ids
    };
    assert_eq!(token_ids(&a), token_ids(&b));
    relay::close().await;
}

#[tokio::test]
async fn live_named_incremental_deploy_then_sync_then_force() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("index.html"), "hello").unwrap();
    fs::write(dir.path().join("other.js"), "new").unwrap();
    let relay = MockRelay::start(vec![]).await;
    let server = Server::start().await;
    let input = live(dir.path(), &relay, &[&server])
        .with("name", "docs")
        .with("fallback", "index.html");
    let signer = auth::from_secret(input.get("sec").unwrap()).await.unwrap();
    let mut config = Config {
        id: Some("docs".into()),
        relays: relay.relays(),
        ..Config::default()
    };
    let old = [
        fixture("/index.html", b"hello"),
        fixture("/other.js", b"old"),
        fixture("/removed", b"old"),
    ];
    let named = signer
        .sign(&manifest::site(&old, &config, 1))
        .await
        .unwrap();
    config.id = None;
    let root = signer
        .sign(&manifest::site(
            &files::scan(dir.path()).unwrap().files,
            &config,
            2,
        ))
        .await
        .unwrap();
    relay.replace(vec![named, root]);
    run(&input).await.unwrap();
    let event = relay.published().pop().unwrap();
    assert_eq!(event.kind, 35128);
    assert_eq!(event.tag("d"), Some("docs"));
    assert_eq!(event.files().len(), 3);
    assert!(event.files().iter().all(|file| file.path != "/removed"));
    assert_eq!(
        event
            .files()
            .iter()
            .find(|f| f.path == "/404.html")
            .unwrap()
            .sha256,
        old[0].sha256
    );
    assert_eq!(server.state().puts.len(), 1);
    assert!(
        relay
            .frames()
            .iter()
            .any(|frame| frame[0] == "REQ" && frame[2]["#d"] == json!(["docs"]))
    );
    relay.replace(vec![event]);
    let mut interactive = deploy(&input).await;
    interactive.signer = signer;
    interactive.relays = relay.relays();
    interactive.config.id = Some("docs".into());
    interactive.select = Some(|question, options| {
        assert!(question.starts_with("No new files"));
        assert!(options[0].starts_with("Sync to all servers"));
        assert_eq!(options[1], "Force re-upload everything");
        assert_eq!(options[2], "Cancel");
        Ok(2)
    });
    interactive.execute(dir.path()).await.unwrap();
    assert_eq!(server.state().puts.len(), 1);
    assert_eq!(relay.published().len(), 1);
    assert!(run(&input).await.unwrap_err().is::<Exit>());
    assert_eq!(relay.published().len(), 1);
    run(&input
        .with("sync", "true")
        .with("concurrency", usize::MAX.to_string()))
    .await
    .unwrap();
    assert_eq!(server.state().puts.len(), 2);
    assert_eq!(server.state().heads.len(), 5);
    run(&input.with("sync", "true").with("non-interactive", "false"))
        .await
        .unwrap();
    assert_eq!(server.state().puts.len(), 2, "both are present");
    run(&input.with("force", "true").with("sync", "true"))
        .await
        .unwrap();
    assert_eq!(
        server.state().puts.len(),
        4,
        "one PUT per file even with both flags"
    );
    relay::close().await;
}

#[tokio::test]
async fn secrets_are_reviewed_before_upload_and_metadata_only_runs_follow_the_live_gate() {
    let dir = tempdir().unwrap();
    let relay = MockRelay::start(vec![]).await;
    let server = Server::start().await;
    let input = live(dir.path(), &relay, &[&server]);
    run(&input
        .with("non-interactive", "false")
        .with("publish-profile", "true"))
    .await
    .unwrap();
    assert!(relay.published().is_empty());
    let handler = input
        .with("publish-app-handler", "true")
        .with("handler-kinds", "1,4")
        .with("name", "application");
    run(&handler).await.unwrap();
    let events = relay.published();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, 31990);
    assert_eq!(events[0].values("k"), ["1", "4"]);

    let data = format!("const TEST = \"nsec1{}e5ycp\";", "q".repeat(58));
    fs::write(dir.path().join("test.js"), data).unwrap();
    let blocked = input.with("scan-level", "low");
    assert!(run(&blocked).await.unwrap_err().is::<Exit>());
    assert!(server.state().heads.is_empty());
    assert!(server.state().puts.is_empty());
    assert_eq!(relay.published().len(), 1);

    run(&input.with("skip-secrets-scan", "true")).await.unwrap();
    assert_eq!(server.state().puts.len(), 1);
    assert_eq!(relay.published().len(), 2);
    relay::close().await;
}

#[tokio::test]
async fn empty_sync_and_force_publish_only_requested_metadata() {
    let dir = tempdir().unwrap();
    let server = Server::start().await;
    for action in ["sync", "force"] {
        let relay = MockRelay::start(vec![]).await;
        let input = live(dir.path(), &relay, &[&server])
            .with("name", "catalog")
            .with("publish-app-handler", "true")
            .with("handler-kinds", "1")
            .with(action, "true");
        let signer = auth::from_secret(input.get("sec").unwrap()).await.unwrap();
        let existing = manifest::site(
            &[fixture("/index.html", b"already deployed")],
            &Config {
                id: Some("catalog".into()),
                relays: relay.relays(),
                ..Config::default()
            },
            1,
        );
        relay.replace(vec![signer.sign(&existing).await.unwrap()]);

        run(&input).await.unwrap();
        let checked_site = relay
            .frames()
            .iter()
            .any(|frame| frame[0] == "REQ" && frame[2]["#d"] == json!(["catalog"]));
        assert_eq!(checked_site, action == "sync", "{action}");
        let events = relay.published();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].kind, 31990,
            "never replace the remote site with an empty manifest"
        );
        assert_eq!(events[0].tag("d"), Some("catalog"));
        assert!(server.state().heads.is_empty());
        assert!(server.state().puts.is_empty());
        relay::close().await;
    }
}

#[tokio::test]
async fn partial_backfill_retries_and_independent_rejections() {
    let dir = tempdir().unwrap();
    for file in ["skipped", "backfill", "one", "missing"] {
        fs::write(dir.path().join(file), file).unwrap();
    }
    let a = Server::start().await;
    let b = Server::start().await;
    let relay = MockRelay::start(vec![]).await;
    let skipped = files::hash(b"skipped");
    let backfill = files::hash(b"backfill");
    let one = files::hash(b"one");
    let missing = files::hash(b"missing");
    a.state()
        .present
        .extend([skipped.clone(), backfill.clone()]);
    b.state().present.insert(skipped.clone());
    a.state().deny.extend([missing.clone(), one.clone()]);
    b.state().deny.insert(missing.clone());
    b.state().transient_failure = true;
    let input = live(dir.path(), &relay, &[&a, &b])
        .with("sync", "true")
        .with("concurrency", "1");
    run(&input).await.unwrap();
    let event = relay.published().pop().unwrap();
    assert_eq!(
        event.files().len(),
        4,
        "all paths retained in a partially available site"
    );
    assert_eq!(a.state().puts.len(), 2);
    assert_eq!(
        b.state().puts.len(),
        4,
        "two uploads, one permanent failure and one retry"
    );
    assert!(!b.state().transient_failure);
    assert!(b.state().present.contains(&backfill));
    assert!(b.state().present.contains(&one));
    for server in [&a, &b] {
        assert!(!server.state().present.contains(&missing));
        assert!(server.state().puts.iter().all(|(hash, _)| hash != &skipped));
    }
    relay.reject("test: read-only");
    assert!(
        run(&input.with("force", "true"))
            .await
            .unwrap_err()
            .is::<Exit>()
    );
    relay::close().await;
}

#[tokio::test]
async fn total_failure_and_changed_files_do_not_count_as_success() {
    let dir = tempdir().unwrap();
    let relay = MockRelay::start(vec![]).await;
    let server = Server::start().await;
    let args = live(dir.path(), &relay, &[&server]);
    let input = args.with("force", "true");
    let files = vec![fixture("/index.html", b"before")];
    let mut state = deploy(&input).await;
    state.relays = relay.relays();
    state.config.relays = state.relays.clone();
    state.config.servers = vec![server.url.clone()];
    fs::write(dir.path().join("index.html"), "after").unwrap();
    let plan = Plan {
        files: files.clone(),
        force: true,
    };
    assert!(
        state
            .transfer_and_publish(dir.path(), plan, &files)
            .await
            .finish()
            .unwrap_err()
            .is::<Exit>()
    );
    assert!(server.state().puts.is_empty());
    assert!(relay.published().is_empty());
    assert!(state.publish_manifest(&[], &[]).await.is_err());
    let valid = fixture("/index.html", b"after");
    let plan = Plan {
        files: vec![files[0].clone(), valid.clone()],
        force: true,
    };
    let successes = upload::send(&state, dir.path(), plan).await.unwrap();
    assert_eq!(successes, std::slice::from_ref(&valid));
    server.state().deny.insert(valid.sha256.clone());
    assert!(run(&input).await.unwrap_err().is::<Exit>());
    state.relays.clear();
    let rejected = Plan {
        files: vec![valid],
        force: true,
    };
    assert!(
        upload::send(&state, dir.path(), rejected)
            .await
            .unwrap_err()
            .to_string()
            .contains("No relays provided")
    );
    relay::close().await;
}

#[tokio::test]
async fn interactive_configuration_and_status_render_each_mode() {
    let mut input = args()
        .with("verbose", "true")
        .with("force", "true")
        .with("sync", "true")
        .with("publish-app-handler", "true");
    let scan = files::Scan {
        files: vec![],
        ignored: vec![".nsyte-ignore".into()],
    };
    display::configuration(&deploy(&args()).await, "Alice", false);
    display::scanned(&deploy(&args()).await, &scan);
    {
        let mut state = deploy(&input).await;
        display::configuration(&state, "Alice", true);
        display::configuration(&state, "Alice", false);
        display::scanned(&state, &scan);
        state.config.id = Some("app".into());
        state.config.fallback = Some("home.html".into());
        state.config.app_handler = Some(json!({"kinds":[42.0, 1059, 3e2, -0.0]}));
        display::configuration(&state, "Alice", false);
        display::configuration(&state, "Alice", true);
        display::scanned(
            &state,
            &files::Scan {
                files: vec![fixture("/index", b"abc")],
                ignored: vec![],
            },
        );
        display::manifest(&state.config, 1);
        state.config.source = Some("https://source.example".into());
        state.config.description = Some("An app".into());
        display::manifest(&state.config, 2);
        display::gateways(&state.config, state.signer.pubkey()).unwrap();
        assert!(!display::manifest_results(&state, &[]));
    }
    input = input.with("handler-kinds", "1,2").with("concurrency", "8");
    display::configuration(&deploy(&input).await, "Alice", false);
    let unlimited = input.with("concurrency", "Infinity");
    display::configuration(&deploy(&unlimited).await, "Alice", true);
    display::scanned(&deploy(&input.with("non-interactive", "true")).await, &scan);
}

#[test]
fn summary_distinguishes_unavailable_servers_partial_results_and_skips() {
    let servers: Vec<String> = vec![
        "https://a.example".into(),
        "http://b.example".into(),
        "c".into(),
    ];
    let ok = UploadResult::default();
    let skipped = UploadResult {
        already_exists: true,
        ..Default::default()
    };
    let failed = |msg: &str| UploadResult {
        error: Some(msg.into()),
        retries: 1,
        ..Default::default()
    };
    let long = "🪴".repeat(61);
    let make = |path: &str, servers| FileResult {
        file: fixture(path, b"txt"),
        servers,
    };
    let pending = make("/pending", vec![]);
    assert!(!pending.success(), "no server has confirmed the upload");
    assert!(
        !pending.skipped(),
        "no server has reported an existing blob"
    );
    let files = vec![
        make(
            "/a",
            vec![ok.clone(), failed("unknown error"), failed(&long)],
        ),
        make(
            "/b",
            vec![ok.clone(), failed("unknown error"), failed("HTTP 400")],
        ),
        make(
            "/c",
            vec![ok.clone(), failed("unknown error"), failed("HTTP 400")],
        ),
        make(
            "/d",
            vec![
                failed(&long),
                failed("unknown error"),
                failed("HTTP 401\x1b[2J\r\n"),
            ],
        ),
    ];
    let started = Instant::now();
    let stats = |completed, failed| ServerProgress {
        total: 4,
        completed,
        failed,
        finished_at: Some(started),
        ..Default::default()
    };
    let data = ProgressData {
        total: 12,
        completed: 3,
        failed: 9,
        server_progress: HashMap::from([
            (servers[0].clone(), stats(3, 1)),
            (servers[1].clone(), stats(0, 4)),
            (servers[2].clone(), stats(0, 4)),
        ]),
        ..Default::default()
    };
    let errors = vec![("gone.txt".into(), "file was deleted".into())];
    let mut report = Report {
        files: &files,
        servers: &servers,
        data: &data,
        errors: &errors,
        started,
        force: false,
        sync: true,
        compact: true,
    };
    let compact = report.server_summary();
    assert!(compact.contains("https://a.example: 3/4 (75%), 1 failed, 1 retries"));
    assert!(compact.contains("http://b.example: 0/4 (0%), 4 failed, 4 retries"));
    let progress = ProgressRenderer::new(12, &servers);
    report.print(&progress);
    report.compact = false;
    let table = ui::strip_ansi(&report.server_summary());
    assert!(!table.contains("unknown error"));
    assert!(table.contains("2× HTTP 400"));
    assert!(table.contains("HTTP 401�[2J��"));
    assert!(!report.server_summary().contains("\x1b[2J"));
    assert!(table.contains(&format!("{}...", "🪴".repeat(47))));
    assert!(table.contains(&format!("{}...", "🪴".repeat(57))));
    report.print(&progress);
    let all = [
        make(
            "/e",
            vec![skipped.clone(), skipped.clone(), skipped.clone()],
        ),
        make("/f", vec![skipped.clone(), skipped.clone(), skipped]),
    ];
    let data = ProgressData {
        total: 6,
        completed: 6,
        skipped: 6,
        server_progress: servers
            .iter()
            .map(|server| {
                (
                    server.clone(),
                    ServerProgress {
                        total: 2,
                        completed: 2,
                        skipped: 2,
                        ..Default::default()
                    },
                )
            })
            .collect(),
        ..Default::default()
    };
    report.files = &all;
    report.data = &data;
    report.errors = &[];
    report.print(&progress);
    let no_files = ProgressData {
        server_progress: servers
            .iter()
            .map(|name| (name.clone(), ServerProgress::default()))
            .collect(),
        ..Default::default()
    };
    report.data = &no_files;
    report.files = &[];
    report.compact = true;
    assert!(report.server_summary().contains("0/0 (100%)"));
    report.servers = &[];
    assert_eq!(report.server_summary(), "No server results available");
}

#[tokio::test]
async fn fallback_reads_are_opt_in_and_never_change_publication_targets() {
    let primary = MockRelay::start(vec![]).await;
    let fallback = MockRelay::start(vec![]).await;
    let basic = args();
    let fallback_options = [
        basic.with("use-fallbacks", "true"),
        basic.with("use-fallback-relays", "true"),
    ];
    let mut state = deploy(&basic).await;
    state.relays = primary.relays();
    state.config.relays = primary.relays();
    let local = fixture("/index.html", b"same");
    let event = state
        .signer
        .sign(&manifest::site(
            std::slice::from_ref(&local),
            &state.config,
            10,
        ))
        .await
        .unwrap();
    fallback.replace(vec![event]);
    assert!(state.remote(&fallback.relays()).await.is_empty());
    assert!(fallback.frames().is_empty());
    for options in &fallback_options {
        state.args = options;
        let remote = state.remote(&fallback.relays()).await;
        assert_eq!(remote.len(), 1);
        assert_eq!(remote[0].sha256, local.sha256);
        assert_eq!(state.relays, primary.relays());
        assert_eq!(state.config.relays, primary.relays());
    }
    assert!(
        state
            .report_remote(Err(anyhow::anyhow!("timeout")))
            .is_empty()
    );
    state.config.source = Some("https://git.example/source".into());
    assert!(state.publish_manifest(&[local], &[]).await.unwrap());
    assert_eq!(primary.published().len(), 1);
    assert!(fallback.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn metadata_discovers_only_writable_outboxes() {
    let main = MockRelay::start(vec![]).await;
    let directory = MockRelay::start(vec![]).await;
    let outbox = MockRelay::start(vec![]).await;
    let inbox = MockRelay::start(vec![]).await;
    let input = args()
        .with("publish-app-handler", "true")
        .with("handler-kinds", "1");
    let mut state = deploy(&input).await;
    state.config.id = Some("app".into());
    state.relays = main.relays();
    let hints = state
        .signer
        .sign(&Template {
            kind: 10002,
            created_at: 1,
            tags: vec![
                vec!["r".into(), outbox.url(), "write".into()],
                vec!["r".into(), inbox.url(), "read".into()],
            ],
            ..Template::default()
        })
        .await
        .unwrap();
    directory.replace(vec![hints]);
    state.publish_metadata(&directory.relays()).await.unwrap();
    for relay in [&main, &directory, &outbox] {
        let events = relay.published();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, 31990);
    }
    assert!(inbox.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn refusing_a_signature_stops_both_manifest_publication_and_blob_transfers() {
    // One manifest signature, then all three attempts to sign the upload authorization.
    auth::with_rejecting_bunker(4, async |url| {
        let dir = tempdir().unwrap();
        let relay = MockRelay::start(vec![]).await;
        let args = args().with("non-interactive", "true");
        let mut state = deploy(&args).await;
        state.signer = auth::from_secret(&url).await.unwrap();
        state.config.source = Some("https://example.test/repo".into());
        state.relays = relay.relays();
        let plan = Plan {
            files: vec![],
            force: false,
        };
        let files = [fixture("/index.html", b"existing")];
        let result = state.transfer_and_publish(dir.path(), plan, &files).await;
        assert!(matches!(result.published, Some(Err(_))));
        assert!(result.finish().unwrap_err().is::<Exit>());
        assert!(relay.published().is_empty());

        fs::write(dir.path().join("index.html"), "existing").unwrap();
        let server = Server::start().await;
        state.config.servers = vec![server.url.clone()];
        let plan = Plan {
            files: files.to_vec(),
            force: false,
        };
        let result = state.transfer_and_publish(dir.path(), plan, &files).await;
        assert!(result.published.is_none());
        assert_eq!(result.uploaded, 0);
        assert!(result.finish().unwrap_err().is::<Exit>());
        assert!(server.state().heads.is_empty());
        assert!(server.state().puts.is_empty());
        assert!(relay.published().is_empty());
    })
    .await;
}
