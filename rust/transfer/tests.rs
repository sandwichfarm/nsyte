use super::*;
use crate::relay::mock::MockRelay;
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};
use tempfile::{TempDir, tempdir};

fn strings<const N: usize>(parts: [&str; N]) -> Vec<String> {
    parts.into_iter().map(str::to_owned).collect()
}

#[test]
fn normalizes_names_and_directory_targets_without_changing_explicit_filenames() {
    for (target, parent) in [
        ("/", "/"),
        (".", "."),
        ("file", "."),
        ("./file", "."),
        ("/file", "/"),
        ("dir/file", "dir"),
    ] {
        assert_eq!(output_parent(Path::new(target)), Path::new(parent));
    }
    assert_eq!(site_type(None), "root site");
    assert_eq!(site_type(Some("")), "root site");
    assert_eq!(site_type(Some("docs")), "named site \"docs\"");
    assert_eq!(normalize_path("  "), "/");
    assert_eq!(normalize_path("  //ø////a\\\\b/  "), "/ø/a/b/");
    assert_eq!(normalize_path("a/b"), "/a/b");
    for remote in ["/img", "/img/", "img", "/img////", "  \\img\\ "] {
        assert_eq!(put_path("./assets/logo.svg", remote), "/img/logo.svg");
    }
    assert_eq!(put_path("C:\\assets\\logo.svg", ""), "/logo.svg");
    assert_eq!(put_path("./logo.svg", "/img/brand.svg"), "/img/brand.svg");
    assert_eq!(put_path("./logo.svg", "img.dot/"), "/img.dot/logo.svg");
    assert_eq!(
        put_path("./index.html", "pages/home.html"),
        "/pages/home.html"
    );
    assert_eq!(put_path("config", ".well-known"), "/.well-known/config");
}

#[test]
fn lookup_distinguishes_invalid_and_missing_entries_and_prefers_first_valid_hash() {
    let mut event = Event {
        tags: vec![
            vec![],
            strings(["path"]),
            strings(["other", "/asset"]),
            strings(["path", "/Asset", "case-sensitive"]),
            strings(["path", "asset"]),
            strings(["path", "/asset", ""]),
        ],
        ..Default::default()
    };
    assert_eq!(
        lookup(&event, "/asset", "root site")
            .unwrap_err()
            .to_string(),
        "Invalid manifest entry for /asset"
    );
    assert_eq!(
        lookup(&event, "/missing", "root site")
            .unwrap_err()
            .to_string(),
        "Path not found in root site: /missing"
    );
    event
        .tags
        .push(strings(["path", "  \\asset", "one", "extra"]));
    event.tags.push(strings(["path", "/asset", "two"]));
    assert_eq!(lookup(&event, "/asset", "root site").unwrap(), "one");
    assert_eq!(
        lookup(&event, "/Asset", "root site").unwrap(),
        "case-sensitive"
    );
}

#[test]
fn updated_manifest_preserves_content_and_all_unrelated_tags_in_order() {
    let source = Event {
        kind: manifest::NAMED_KIND,
        content: "same content".into(),
        created_at: 20,
        tags: vec![
            strings(["d", "docs"]),
            strings(["path", "img\\a.svg", "old"]),
            strings(["title", "Docs"]),
            strings(["path", "/img//a.svg", "second copy"]),
            strings(["path", "/img/A.svg", "untouched"]),
            strings(["extra", "one", "two"]),
        ],
        ..Default::default()
    };
    let file = FileEntry {
        path: "img/a.svg".into(),
        sha256: "new".into(),
        ..Default::default()
    };
    let actual = updated_manifest(&source, &file, 42);
    assert_eq!(actual.created_at, 42);
    assert_eq!(actual.kind, source.kind);
    assert_eq!(actual.content, source.content);
    assert_eq!(
        actual.tags,
        vec![
            strings(["d", "docs"]),
            strings(["title", "Docs"]),
            strings(["path", "/img/A.svg", "untouched"]),
            strings(["extra", "one", "two"]),
            strings(["path", "/img/a.svg", "new"]),
        ]
    );
    assert_eq!(source.tags.len(), 6);

    let summary = put_summary(
        "root site",
        "./a.svg",
        &file,
        "event-id",
        &strings(["https://b1.example", "https://b2.example"]),
        &strings(["wss://r1.example", "wss://r2.example"]),
    );
    assert_eq!(
        ui::strip_ansi(&summary),
        "Updated root site: img/a.svg\nUploaded from: ./a.svg\nBlob: new\nManifest: event-id\nServers: https://b1.example, https://b2.example\nRelays: wss://r1.example, wss://r2.example"
    );
    let empty = put_summary("root site", "a", &file, "id", &[], &[]);
    assert!(ui::strip_ansi(&empty).ends_with("Servers: none\nRelays: none"));
}

#[tokio::test]
async fn read_upload_uses_local_mime_type_and_checks_file_metadata() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("page.html");
    let local = path.to_str().unwrap();
    assert!(load_file("", "/").await.is_err());
    assert!(
        load_file(local, "/")
            .await
            .unwrap_err()
            .to_string()
            .contains(local)
    );
    assert!(
        load_file(dir.path().to_str().unwrap(), "/")
            .await
            .unwrap_err()
            .to_string()
            .starts_with("Local path is not a file:")
    );
    fs::write(&path, [0, 0xff, 0x80]).unwrap();
    let (file, bytes) = load_file(local, "/image.png").await.unwrap();
    assert_eq!(file.path, "/image.png");
    assert_eq!(file.size, 3);
    assert_eq!(bytes, [0, 255, 128]);
    assert_eq!(file.sha256, files::hash(&bytes));
    assert!(file.content_type.starts_with("text/html"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // A privileged runner may still read mode 000. In either case verify
        // the command agrees with the OS and gives the failing operation and path.
        let expected = fs::read(&path)
            .err()
            .map(|e| format!("{e}: readfile '{local}'"));
        let error = load_file(local, "/").await.err().map(|e| e.to_string());
        assert_eq!(error, expected);
    }
}

// All network calls in these tests go to loopback servers. The transfer commands see
// real signed manifests, HTTP bytes, HEAD verification, and relay acknowledgements.
pub(super) async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}/")
}

#[derive(Default)]
struct Blobs {
    data: HashMap<String, Vec<u8>>,
    calls: Vec<(Method, String)>,
    puts: Vec<HeaderMap>,
    deny_put: bool,
    unavailable_once: bool,
}

type SharedBlobs = Arc<Mutex<Blobs>>;

async fn respond(
    State(store): State<SharedBlobs>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Vec<u8>) {
    let mut blobs = store.lock().unwrap();
    let path = uri.path().trim_start_matches('/');
    blobs.calls.push((method.clone(), path.to_owned()));
    if method == Method::PUT && path == "upload" {
        blobs.puts.push(headers);
        if std::mem::take(&mut blobs.unavailable_once) {
            return (StatusCode::SERVICE_UNAVAILABLE, vec![]);
        }
        if blobs.deny_put {
            return (StatusCode::FORBIDDEN, vec![]);
        }
        blobs.data.insert(files::hash(&body), body.to_vec());
        return (StatusCode::OK, vec![]);
    }
    match blobs.data.get(path) {
        Some(data) => (StatusCode::OK, data.clone()),
        None => (StatusCode::NOT_FOUND, vec![]),
    }
}

async fn blossom_server(deny_put: bool) -> (String, SharedBlobs) {
    let store = Arc::new(Mutex::new(Blobs {
        deny_put,
        ..Default::default()
    }));
    let url = serve(Router::new().fallback(respond).with_state(store.clone())).await;
    (url, store)
}

struct Project {
    dir: TempDir,
    relay: MockRelay,
    key: String,
    signer: auth::Signer,
}

impl Project {
    async fn start() -> Self {
        let dir = tempdir().unwrap();
        let relay = MockRelay::start(vec![]).await;
        let key = "02".repeat(32);
        let signer = auth::from_secret(&key).await.unwrap();
        fs::write(
            dir.path().join("config.json"),
            json!({
                "relays":relay.relays(), "servers":[], "bunkerPubkey":signer.pubkey(),
            })
            .to_string(),
        )
        .unwrap();
        Self {
            dir,
            relay,
            key,
            signer,
        }
    }

    fn args(&self, args: &[&str]) -> Args {
        let parsed = Args::parse_from(args.iter().copied()).unwrap().with(
            "config",
            self.dir.path().join("config.json").to_str().unwrap(),
        );
        if args[0] == "put" {
            parsed.with("sec", &self.key)
        } else {
            parsed
        }
    }

    async fn site(&self, name: Option<&str>, mut tags: Vec<Vec<String>>) -> Event {
        let kind = if let Some(name) = name {
            tags.insert(0, strings(["d", name]));
            manifest::NAMED_KIND
        } else {
            manifest::ROOT_KIND
        };
        let event = self
            .signer
            .sign(&Template {
                kind,
                tags,
                content: "original".into(),
                created_at: 1_700_000_000,
            })
            .await
            .unwrap();
        self.relay.replace(vec![event.clone()]);
        event
    }
}

#[tokio::test]
async fn downloads_validate_relay_overrides_after_the_author_and_before_any_network_io() {
    let project = Project::start().await;
    let missing = project.dir.path().join("missing-config.json");
    let invalid = project.dir.path().join("invalid-config.json");
    fs::write(&invalid, "{").unwrap();
    let config = config::load(&project.args(&["download"])).unwrap();
    for (args, prefix) in [
        (
            project.args(&["get", "index.html", "--relays", "bad host"]),
            "",
        ),
        (
            project.args(&["download", "-r", "bad host"]),
            "Error downloading files: ",
        ),
        (
            project.args(&["dl", "--relays", "bad host"]),
            "Error downloading files: ",
        ),
    ] {
        let config_error = run(&args.with("config", invalid.to_str().unwrap()))
            .await
            .unwrap_err();
        assert!(
            config_error
                .to_string()
                .contains("Invalid JSON in configuration file")
        );
        let owner_error = run(&args.with("config", missing.to_str().unwrap()))
            .await
            .unwrap_err();
        assert_eq!(
            owner_error.to_string(),
            format!(
                "{prefix}No public key available. Provide --pubkey, --sec, or configure a bunker."
            )
        );
        assert_eq!(
            run(&args).await.unwrap_err().to_string(),
            format!("{prefix}Invalid relay URL: bad host")
        );
        let valid = args.with("relays", "override.example, wss://override.example");
        let (owner, relays) = download_source(&valid, &config).await.unwrap();
        assert_eq!(owner, project.signer.pubkey());
        assert_eq!(relays, ["wss://override.example/"]);
    }
    assert!(project.relay.frames().is_empty());
    relay::close().await;
}

#[test]
fn put_only_accepts_project_relay_settings() {
    let error = Args::parse_from(["put", "file", "/", "--relays", "bad host"]).unwrap_err();
    assert!(error.to_string().contains("Unknown option \"--relays\""));
}

#[tokio::test]
async fn get_traverses_ordered_unique_sources_and_emits_verbatim_bytes_or_creates_parents() {
    let project = Project::start().await;
    let (first, missing) = blossom_server(false).await;
    let (second, corrupt) = blossom_server(false).await;
    let (third, good) = blossom_server(false).await;
    let data = b"\xff\0first\nsecond";
    let hash = files::hash(data);
    corrupt
        .lock()
        .unwrap()
        .data
        .insert(hash.clone(), b"wrong".to_vec());
    good.lock()
        .unwrap()
        .data
        .insert(hash.clone(), data.to_vec());
    project
        .site(
            Some("docs"),
            vec![
                strings(["path", "/dir//file.bin", &hash]),
                strings(["server", &first]),
                strings(["server", &third]),
            ],
        )
        .await;
    let args = project.args(&[
        "get",
        "dir\\file.bin",
        "-d",
        "docs",
        "-s",
        &format!("{first},{second},{second}"),
    ]);
    let mut output = Vec::new();
    get(&args, &mut output).await.unwrap();
    assert_eq!(output, data);
    for store in [&missing, &corrupt, &good] {
        assert_eq!(
            store.lock().unwrap().calls,
            vec![(Method::GET, hash.clone())]
        );
    }
    let file = project.dir.path().join("nested/here.bin");
    run(&args.with("output", file.to_str().unwrap()))
        .await
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), data);
    let fail = args.with("output", project.dir.path().to_str().unwrap());
    assert!(
        run(&fail)
            .await
            .unwrap_err()
            .to_string()
            .contains(": writefile '")
    );
    let invalid_parent = args.with("output", file.join("child").to_str().unwrap());
    assert!(
        run(&invalid_parent)
            .await
            .unwrap_err()
            .to_string()
            .contains(": mkdir '")
    );
    let (mut writer, reader) = tokio::io::duplex(128);
    drop(reader);
    assert!(get(&args, &mut writer).await.is_err());
    // A buffered pipe can first report a broken reader at flush time.
    let mut buffered = tokio::io::BufWriter::new(writer);
    assert!(get(&args, &mut buffered).await.is_err());
    relay::close().await;
}

#[tokio::test]
async fn get_reports_distinct_manifest_server_and_http_failures() {
    let project = Project::start().await;
    let args = project.args(&["get", "index.html"]);
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "No manifest found for root site."
    );
    let tag = strings(["path", "/index.html", &files::hash(b"payload")]);
    project.site(None, vec![tag]).await;
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "No download servers found in options, manifest, or user server list."
    );
    let (missing, _) = blossom_server(false).await;
    assert_eq!(
        run(&args.with("servers", &missing))
            .await
            .unwrap_err()
            .to_string(),
        "Unable to download /index.html from any configured server."
    );
    let forbidden = serve(Router::new().fallback(|| async { StatusCode::FORBIDDEN })).await;
    assert_eq!(
        run(&args.with("servers", &forbidden))
            .await
            .unwrap_err()
            .to_string(),
        "HTTP 403: Forbidden"
    );
    relay::close().await;
}

#[tokio::test]
async fn download_uses_declared_servers_and_reports_empty_sites_without_an_extra_error() {
    let project = Project::start().await;
    let empty = run(&project.args(&["download", "-d", "empty"]))
        .await
        .unwrap_err();
    assert_eq!(empty.downcast_ref::<Exit>().unwrap().0, 1);
    let empty_root = run(&project.args(&["download"])).await.unwrap_err();
    assert_eq!(empty_root.downcast_ref::<Exit>().unwrap().0, 1);
    let (server, store) = blossom_server(false).await;
    let hash = files::hash(b"site");
    store
        .lock()
        .unwrap()
        .data
        .insert(hash.clone(), b"site".to_vec());
    project
        .site(
            None,
            vec![
                strings(["path", "/sub/nested.html", &hash]),
                strings(["path", "/a.html", &hash]),
            ],
        )
        .await;
    let out = project.dir.path().join("out");
    let args = project.args(&["dl", "-s", &server, "-o", out.to_str().unwrap(), "-v"]);
    run(&args).await.unwrap();
    assert_eq!(fs::read(out.join("a.html")).unwrap(), b"site");
    assert_eq!(fs::read(out.join("sub/nested.html")).unwrap(), b"site");
    assert_eq!(
        run(&args.with("output", " "))
            .await
            .unwrap_err()
            .to_string(),
        "Error downloading files: Output directory is required"
    );
    relay::close().await;
}

#[tokio::test]
async fn put_requires_project_existing_site_and_upload_targets() {
    let project = Project::start().await;
    let path = project.dir.path().join("data.txt");
    fs::write(&path, "unchanged").unwrap();
    let args = project.args(&["put", path.to_str().unwrap(), "/"]);
    let missing = project.dir.path().join("absent.json");
    let error = run(&args.with("config", missing.to_str().unwrap()))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "No .nsite/config.json found. Run 'nsyte init' first."
    );
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "No existing manifest found for root site."
    );
    project.site(None, vec![]).await;
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "No upload servers found in the manifest or your Blossom server list."
    );
    assert!(project.relay.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn put_dry_run_writes_unsigned_manifest_and_never_touches_blossom() {
    let project = Project::start().await;
    let (server, store) = blossom_server(false).await;
    let path = project.dir.path().join("file.txt");
    fs::write(&path, "replacement").unwrap();
    let event = project
        .site(
            Some("docs"),
            vec![
                strings(["path", "nested\\file.txt", "old"]),
                strings(["server", &server]),
                strings(["title", "Original title"]),
            ],
        )
        .await;
    let output = project.dir.path().join("preview");
    let args = project.args(&[
        "put",
        path.to_str().unwrap(),
        "/nested",
        "-n",
        "docs",
        "--dry-run",
        "--dry-run-output",
        output.to_str().unwrap(),
        "--dry-run-show-kinds",
        "35128",
        "--created-at",
        "1700000020",
    ]);
    run(&args).await.unwrap();
    let draft: Value =
        serde_json::from_slice(&fs::read(output.join("put-manifest-35128.json")).unwrap()).unwrap();
    assert_eq!(
        draft,
        json!({
            "kind":35128, "pubkey":event.pubkey, "created_at":1700000020, "content":"original",
            "tags":[["d","docs"],["server",server],["title","Original title"],
                    ["path","/nested/file.txt",files::hash(b"replacement")]],
        })
    );
    assert!(project.relay.published().is_empty());
    assert!(store.lock().unwrap().calls.is_empty());
    relay::close().await;
}

#[tokio::test]
async fn put_accepts_partial_success_and_publishes_to_all_trusted_relays() {
    let project = Project::start().await;
    let second = MockRelay::start(vec![]).await;
    second.reject("blocked: test");
    let (good_url, good) = blossom_server(false).await;
    let (bad_url, bad) = blossom_server(true).await;
    let path = project.dir.path().join("page.html");
    fs::write(&path, b"new body").unwrap();
    let event = project
        .site(
            Some("docs"),
            vec![
                strings(["relay", &second.url()]),
                strings(["server", &bad_url]),
                strings(["server", &good_url]),
                strings(["path", "/new/home.html", "previous"]),
            ],
        )
        .await;
    let args = project.args(&[
        "put",
        path.to_str().unwrap(),
        "new/home.html",
        "-n",
        "docs",
        "--created-at",
        "1700000001",
    ]);
    run(&args).await.unwrap();
    let published = project.relay.published();
    assert_eq!(published.len(), 1);
    assert_eq!(second.published(), published);
    let signed = &published[0];
    assert!(relay::verify(signed));
    assert_eq!(signed.pubkey, event.pubkey);
    assert_eq!(signed.kind, event.kind);
    assert_eq!(signed.content, event.content);
    assert_eq!(signed.created_at, event.created_at + 1);
    let hash = files::hash(b"new body");
    assert_eq!(
        signed.tags.last().unwrap(),
        &strings(["path", "/new/home.html", &hash])
    );
    {
        let blobs = good.lock().unwrap();
        assert_eq!(blobs.data[&hash], b"new body");
        assert_eq!(
            blobs.calls,
            vec![
                (Method::HEAD, hash.clone()),
                (Method::PUT, "upload".into()),
                (Method::HEAD, hash.clone()),
            ]
        );
        let request = &blobs.puts[0];
        let auth = request["authorization"].to_str().unwrap();
        assert_eq!(bad.lock().unwrap().puts[0]["authorization"], auth);
        assert!(
            request["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        let payload = STANDARD
            .decode(auth.strip_prefix("Nostr ").unwrap())
            .unwrap();
        let authorization: Event = serde_json::from_slice(&payload).unwrap();
        assert!(relay::verify(&authorization));
        assert_eq!(authorization.pubkey, event.pubkey);
        assert_eq!(authorization.kind, 24242);
        assert_eq!(authorization.tag("x"), Some(hash.as_str()));
    }
    relay::close().await;
}

#[tokio::test]
async fn put_does_not_publish_when_upload_failed_and_fails_if_all_relays_reject() {
    let project = Project::start().await;
    let (server, store) = blossom_server(true).await;
    let path = project.dir.path().join("data.bin");
    fs::write(&path, "blob").unwrap();
    project.site(None, vec![strings(["server", &server])]).await;
    let args = project.args(&["put", path.to_str().unwrap(), "/"]);
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "Failed to upload to any server"
    );
    assert!(project.relay.published().is_empty());
    store
        .lock()
        .unwrap()
        .data
        .insert(files::hash(b"blob"), b"blob".to_vec());
    project.relay.reject("blocked: test");
    assert_eq!(
        run(&args).await.unwrap_err().to_string(),
        "Failed to publish updated site manifest."
    );
    assert!(!project.relay.published().is_empty());
    assert_eq!(store.lock().unwrap().puts.len(), 1);
    relay::close().await;
}

#[tokio::test]
async fn get_and_put_can_use_the_owners_published_server_list_without_manifest_hints() {
    let project = Project::start().await;
    let (server, store) = blossom_server(false).await;
    let list = project
        .signer
        .sign(&Template {
            kind: 10063,
            tags: vec![strings(["server", &server])],
            created_at: 1_700_000_000,
            ..Default::default()
        })
        .await
        .unwrap();
    project.relay.replace(vec![list]);
    let filter = json!({"authors": [project.signer.pubkey()], "kinds":[10063]});
    let cached = relay::query(&project.relay.relays(), filter).await.unwrap();
    assert_eq!(cached.len(), 1);
    project.site(None, vec![]).await;
    let path = project.dir.path().join("empty.bin");
    fs::write(&path, []).unwrap();
    run(&project.args(&["put", path.to_str().unwrap(), "/"]))
        .await
        .unwrap();
    let published = project.relay.published();
    assert_eq!(published.len(), 1);
    project.relay.replace(published);
    let mut out = vec![];
    get(&project.args(&["get", "/empty.bin"]), &mut out)
        .await
        .unwrap();
    assert!(out.is_empty());
    assert_eq!(
        store.lock().unwrap().calls.last(),
        Some(&(Method::GET, files::hash(b"")))
    );
    relay::close().await;
}

#[tokio::test]
async fn refuses_unrelated_commands_before_reading_any_project() {
    assert_eq!(
        run(&Args::default()).await.unwrap_err().to_string(),
        "Unknown transfer command"
    );
}

#[tokio::test]
async fn put_retries_an_unavailable_server_with_the_original_authorization() {
    let (url, store) = blossom_server(false).await;
    store.lock().unwrap().unavailable_once = true;
    let signer = auth::from_secret(&"03".repeat(32)).await.unwrap();
    let bytes = b"retry";
    let file = FileEntry {
        path: "/retry".into(),
        sha256: files::hash(bytes),
        ..Default::default()
    };
    let servers = vec![url];
    let successful = upload(&servers, &signer, &file, bytes).await.unwrap();
    assert_eq!(successful, servers);
    let blobs = store.lock().unwrap();
    assert_eq!(blobs.puts.len(), 2);
    assert_eq!(
        blobs.puts[0]["authorization"],
        blobs.puts[1]["authorization"]
    );
    assert_eq!(blobs.data[&file.sha256], bytes);
}

#[tokio::test]
async fn command_errors_preserve_context_and_never_publish() {
    let project = Project::start().await;
    project.site(None, vec![strings(["path", "/broken"])]).await;
    let mut get = project.args(&["get", "/broken"]);
    assert_eq!(
        run(&get).await.unwrap_err().to_string(),
        "Invalid manifest entry for /broken"
    );
    assert!(run(&get.with("pubkey", "invalid")).await.is_err());
    get.positional.clear();
    assert_eq!(
        run(&get).await.unwrap_err().to_string(),
        "A remote path is required."
    );
    let mut put = project.args(&["put", "missing", "/"]);
    assert!(run(&put.with("sec", "bad")).await.is_err());
    assert!(
        run(&put)
            .await
            .unwrap_err()
            .to_string()
            .contains(": stat '")
    );
    put.positional.pop();
    assert_eq!(
        run(&put).await.unwrap_err().to_string(),
        "A remote path is required."
    );
    put.positional.pop();
    assert_eq!(
        run(&put).await.unwrap_err().to_string(),
        "A local file is required."
    );
    let local = project.dir.path().join("file");
    fs::write(&local, b"preserved").unwrap();
    let dry = project.args(&[
        "put",
        local.to_str().unwrap(),
        "/",
        "--dry-run",
        "--dry-run-output",
        local.to_str().unwrap(),
    ]);
    assert!(run(&dry).await.is_err());
    assert_eq!(fs::read(&local).unwrap(), b"preserved");
    let download = project.args(&["download"]);
    let missing = project.dir.path().join("missing-config.json");
    let error = run(&download.with("config", missing.to_str().unwrap()))
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("Error downloading files: No public key available.")
    );
    fs::write(project.dir.path().join("config.json"), "{").unwrap();
    for args in [get, put, download] {
        assert!(
            run(&args)
                .await
                .unwrap_err()
                .to_string()
                .contains("Invalid JSON in configuration file")
        );
    }
    assert!(project.relay.published().is_empty());
    relay::close().await;
}

#[tokio::test]
async fn denied_remote_upload_authorizations_never_reach_a_blossom_server() {
    let (url, store) = blossom_server(false).await;
    let bytes = b"private draft";
    let file = FileEntry {
        path: "/draft".into(),
        sha256: files::hash(bytes),
        ..Default::default()
    };
    auth::with_rejecting_bunker(3, async |link| {
        let signer = auth::from_secret(&link).await.unwrap();
        let err = upload(std::slice::from_ref(&url), &signer, &file, bytes)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "request rejected");
    })
    .await;
    assert!(store.lock().unwrap().calls.is_empty());
}
