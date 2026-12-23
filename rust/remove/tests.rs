use super::*;
use crate::{relay::mock::MockRelay, ui::strip_ansi};
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, header::AUTHORIZATION},
    routing::delete,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinHandle};

fn test_key() -> String {
    hex::encode([1; 32])
}

async fn manifest(name: Option<&str>, tags: Value) -> Event {
    let signer = auth::from_secret(&test_key()).await.unwrap();
    let mut tags: Vec<Vec<String>> = serde_json::from_value(tags).unwrap();
    if let Some(name) = name {
        tags.insert(0, vec!["d".into(), name.into()]);
    }
    signer
        .sign(&Template {
            kind: if name.is_some() { 35128 } else { 15128 },
            created_at: 1_700_000_000,
            tags,
            content: String::new(),
        })
        .await
        .unwrap()
}

fn expected_tags(event: &Event) -> Value {
    let address = format!(
        "{}:{}:{}",
        event.kind,
        event.pubkey,
        event.tag("d").unwrap_or_default()
    );
    json!([
        ["k", event.kind.to_string()],
        ["e", event.id],
        ["a", address],
        ["client", "nsyte"]
    ])
}

#[tokio::test]
async fn nip09_references_replaceable_history_but_leaves_id_only_targets_bare() {
    let signer = auth::from_secret(&test_key()).await.unwrap();
    for name in [None, Some("blog")] {
        let event = manifest(name, json!([])).await;
        let target = rustic_applesauce::Event::from(&event);
        let draft = delete_template([&target, &target], 123).await.unwrap();
        assert_eq!(draft.created_at, 123);
        assert_eq!(draft.kind, 5);
        assert_eq!(draft.content, "");
        assert_eq!(json!(draft.tags), expected_tags(&event));
        let signed = signer.sign(&draft).await.unwrap();
        assert!(relay::verify(&signed));
        assert_eq!(signed.template(), draft);
    }
    let id = "a".repeat(64);
    let bare = delete_template([id.as_str()], 0).await.unwrap();
    assert_eq!(bare.created_at, 0);
    assert_eq!(json!(bare.tags), json!([["e", id], ["client", "nsyte"]]));
}

#[test]
fn signer_check_applies_to_stored_named_deletes_only() {
    let config = Config {
        bunker_pubkey: Some("account".into()),
        servers: vec!["http://127.0.0.1:1".into()],
        ..Config::default()
    };
    let args = Args::parse_from(["delete", "-d", "blog", "--include-blobs"])
        .unwrap()
        .with("servers", "");
    let target = Target::new(&args, &config);
    assert_eq!(target.servers, config.servers);
    let mut out = Vec::new();
    let result = target.check_identity(&args, &config, "other", &mut out);
    assert_exit_one(result);
    assert!(text(out).contains("Pubkey mismatch between resolved pubkey and signer"));
    target
        .check_identity(&args, &config, "account", &mut io::sink())
        .unwrap();
    let prompt = Args::parse_from(["delete", "-d", "blog", "--prompt-sec"]).unwrap();
    target
        .check_identity(&prompt, &config, "other", &mut io::sink())
        .unwrap();
    let explicit = args.with("sec", test_key());
    target
        .check_identity(&explicit, &config, "other", &mut io::sink())
        .unwrap();
}

#[test]
fn confirmation_handles_defaults_invalid_retries_and_exact_names() {
    let config = Config::default();
    let delete = Args::parse_from(["delete", "--name", "blog"]).unwrap();
    let target = Target::new(&delete, &config);
    for input in ["", "\n", "No\n", "N\r\n", "yesterday\n"] {
        assert!(
            !target
                .confirm(Some(&mut input.as_bytes()), &mut io::sink())
                .unwrap()
        );
    }
    let mut malformed = &[0xff, b'\n'][..];
    let bad_input = target
        .confirm(Some(&mut malformed), &mut io::sink())
        .unwrap_err();
    assert_eq!(
        bad_input.downcast::<io::Error>().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    let mut out = Vec::new();
    assert!(
        target
            .confirm(Some(&mut "nope\r\nYeS\r\n".as_bytes()), &mut out)
            .unwrap()
    );
    let out = text(out);
    assert_eq!(
        out.matches("Are you sure you want to delete this site?")
            .count(),
        2
    );
    assert!(out.contains("This cannot be undone. (y/N)"));
    assert!(out.contains("Invalid answer."));
    for (name, expected) in [("", "undeploy"), ("blog", "blog")] {
        let args = Args::parse_from(["undeploy"]).unwrap().with("name", name);
        let target = Target::new(&args, &config);
        let mut out = Vec::new();
        assert!(
            target
                .confirm(Some(&mut format!("{expected}\r\n").as_bytes()), &mut out)
                .unwrap()
        );
        assert!(text(out).contains(&format!("Type \"{expected}\" to confirm")));
        assert!(
            target
                .confirm(
                    Some(&mut format!("  {expected}  \n").as_bytes()),
                    &mut io::sink()
                )
                .unwrap()
        );
        for incorrect in ["yes\n", "Blog\n", "bl og\n", "\n", ""] {
            assert!(
                !target
                    .confirm(Some(&mut incorrect.as_bytes()), &mut io::sink())
                    .unwrap()
            );
        }
    }
}

fn text(bytes: Vec<u8>) -> String {
    strip_ansi(&String::from_utf8(bytes).unwrap())
}

fn assert_exit_one(result: Result<()>) {
    assert_eq!(result.unwrap_err().downcast::<Exit>().unwrap().0, 1);
}

#[derive(Clone)]
struct Deletion {
    server: String,
    hash: String,
    authorization: Event,
    published_first: bool,
}

#[derive(Clone)]
struct Endpoints {
    relay: Arc<MockRelay>,
    requests: Arc<Mutex<Vec<Deletion>>>,
}

// Record signed HTTP requests and the state of the relay as each one arrives.
async fn handle_delete(
    State(endpoints): State<Endpoints>,
    Path((server, hash)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, &'static str) {
    let authorization = headers[AUTHORIZATION].to_str().unwrap();
    let bytes = STANDARD
        .decode(authorization.strip_prefix("Nostr ").unwrap())
        .unwrap();
    endpoints.requests.lock().unwrap().push(Deletion {
        server,
        hash: hash.clone(),
        authorization: serde_json::from_slice(&bytes).unwrap(),
        published_first: !endpoints.relay.published().is_empty(),
    });
    match hash.as_str() {
        "missing" => (StatusCode::NOT_FOUND, ""),
        "denied" => (StatusCode::FORBIDDEN, "access denied"),
        "busy" => (StatusCode::SERVICE_UNAVAILABLE, ""),
        _ => (StatusCode::NO_CONTENT, ""),
    }
}

struct Site {
    dir: TempDir,
    endpoints: Endpoints,
    server: String,
    http: JoinHandle<()>,
}

impl Site {
    async fn start(events: Vec<Event>) -> Self {
        let endpoints = Endpoints {
            relay: Arc::new(MockRelay::start(events).await),
            requests: Arc::default(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/{server}/{hash}", delete(handle_delete))
            .with_state(endpoints.clone());
        let http = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let config = json!({
            "relays": endpoints.relay.relays(),
            "servers": [format!("{server}/one/")],
            "id": "ignore-me",
        });
        std::fs::write(dir.path().join("config.json"), config.to_string()).unwrap();
        Self {
            dir,
            endpoints,
            server,
            http,
        }
    }

    fn args(&self, arguments: &[&str]) -> Args {
        Args::parse_from(arguments.iter().copied())
            .unwrap()
            .with(
                "config",
                self.dir.path().join("config.json").to_str().unwrap(),
            )
            .with("sec", test_key())
    }

    async fn invoke(&self, args: Args, input: &str) -> (Result<()>, String) {
        let mut output = Vec::new();
        let result = execute(&args, Some(&mut input.as_bytes()), &mut output).await;
        relay::close().await;
        (result, text(output))
    }

    fn requests(&self) -> Vec<Deletion> {
        self.endpoints.requests.lock().unwrap().clone()
    }

    fn published(&self) -> Vec<Event> {
        self.endpoints.relay.published()
    }

    fn assert_read_only(&self) {
        assert!(self.requests().is_empty());
        assert!(self.published().is_empty());
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.http.abort();
    }
}

#[tokio::test]
async fn missing_config_invalid_credentials_and_no_relays_stop_before_discovery() {
    let site = Site::start(vec![]).await;
    let missing = site.dir.path().join("absent.json");
    let args = site
        .args(&["delete"])
        .with("config", missing.to_str().unwrap());
    assert_exit_one(run(&args).await);
    for command in ["delete", "undeploy"] {
        let args = site.args(&[command]);
        let (result, out) = site.invoke(args.with("sec", "bad"), "").await;
        assert_exit_one(result);
        assert!(out.contains("Failed to create signer: Invalid secret format."));
        let (result, out) = site.invoke(args.with("relays", ","), "").await;
        assert_exit_one(result);
        assert!(out.contains(NO_RELAYS));
    }
    assert!(site.endpoints.relay.frames().is_empty());
    site.assert_read_only();
}

#[tokio::test]
async fn interrupting_the_signing_prompt_preserves_the_exit_status() -> Result<()> {
    if crate::test_pty::in_prompt_child() {
        let args = Args::parse_from([
            "undeploy",
            "--config",
            "config.json",
            "--prompt-sec",
            "--relays",
            ",",
        ])?;
        let error = run(&args).await.unwrap_err();
        assert_eq!(error.downcast::<Exit>()?.0, 130);
        return Ok(());
    }

    let home = tempfile::tempdir()?;
    let config = json!({"relays": ["ws://127.0.0.1:1"], "servers": ["http://127.0.0.1:1"]});
    std::fs::write(home.path().join("config.json"), config.to_string())?;
    let output = crate::test_pty::answer_prompt(
        home.path(),
        "remove::tests::interrupting_the_signing_prompt_preserves_the_exit_status",
        "Enter your nsec or nbunksec",
        b"\x03",
    )?;
    assert!(!output.contains("Failed to create signer"), "{output}");
    Ok(())
}

#[tokio::test]
async fn malformed_config_preserves_command_specific_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, "{").unwrap();
    for (command, prefix) in [
        ("delete", "Error deleting"),
        ("undeploy", "Error undeploying"),
    ] {
        let args = Args::parse_from([command, "--config", path.to_str().unwrap()]).unwrap();
        let error = run(&args).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{prefix}: Invalid JSON in configuration file")
        );
    }
}

#[tokio::test]
async fn missing_manifests_report_the_requested_site_and_never_delete() {
    let site = Site::start(vec![]).await;
    for (args, expected) in [
        (site.args(&["delete"]), "No root site manifest event found."),
        (
            site.args(&["delete", "-d", "blog"]),
            "No manifest event found for named site \"blog\"",
        ),
        (
            site.args(&["undeploy"]),
            "No manifest event found for root site.",
        ),
        (
            site.args(&["undeploy", "-d", "blog"]),
            "No manifest event found for named site \"blog\".",
        ),
    ] {
        let (result, output) = site.invoke(args, "yes\n").await;
        assert_exit_one(result);
        assert!(output.ends_with(&format!("{expected}\n")));
    }
    site.assert_read_only();
}

#[tokio::test]
async fn dry_runs_are_unsigned_reproducible_and_never_prompt_or_write_to_services() {
    let paths = json!([
        ["path", "/index.html", "alpha"],
        ["path", "/404.html", "alpha"],
        ["path", "/empty", ""],
        ["path", "/short"],
        ["path", "/style.css", "beta"],
        ["path", "/sixth", "gamma"],
        ["path", "/seventh", "beta"],
        ["x", "ignore"]
    ]);
    let root = manifest(None, paths.clone()).await;
    let named = manifest(Some("blog"), paths).await;
    let site = Site::start(vec![root.clone(), named.clone()]).await;
    for (command, event, file, blobs) in [
        (vec!["delete"], &root, "delete-5.json", false),
        (
            vec!["delete", "-d", "blog", "--include-blobs"],
            &named,
            "delete-5.json",
            true,
        ),
        (vec!["undeploy"], &root, "undeploy-delete-5.json", true),
        (
            vec!["undeploy", "-d", "blog"],
            &named,
            "undeploy-delete-5.json",
            true,
        ),
    ] {
        let args = site
            .args(&command)
            .with("dry-run", "true")
            .with("created-at", "1700000001")
            .with("dry-run-show-kinds", "5")
            .with("dry-run-output", site.dir.path().to_str().unwrap());
        let (result, output) = site.invoke(args, "yes\n").await;
        result.unwrap();
        assert!(output.contains("  - /index.html\n  - /404.html\n  - /empty\n  - /short\n  - /style.css\n  ... and 2 more files\n"));
        assert!(!output.contains("/sixth"));
        assert!(!output.contains("to confirm"));
        assert!(!output.contains("Are you sure"));
        assert!(output.contains("Dry run only: delete event was not signed or published."));
        assert_eq!(
            output.contains("3 blob(s) would be deleted from 1 server(s)."),
            blobs
        );
        let draft: Value =
            serde_json::from_slice(&std::fs::read(site.dir.path().join(file)).unwrap()).unwrap();
        assert_eq!(
            draft,
            json!({
                "kind": 5, "created_at": 1700000001, "content": "", "tags": expected_tags(event)
            })
        );
        site.assert_read_only();
    }
}

#[tokio::test]
async fn both_cancellations_are_successful_without_any_mutation() {
    let root = manifest(None, json!([["path", "/x\u{1b}[2J", "one"]])).await;
    let named = manifest(Some("blog"), json!([["path", "/index", "two"]])).await;
    let site = Site::start(vec![root, named]).await;
    let (result, output) = site
        .invoke(site.args(&["delete", "--include-blobs"]), "\n")
        .await;
    result.unwrap();
    assert!(output.contains("This will delete root site (1 files):"));
    assert!(output.contains("/x�[2J"));
    assert!(output.contains("Are you sure you want to delete the root site?"));
    assert!(output.contains("Delete cancelled."));
    let (result, output) = site
        .invoke(site.args(&["undeploy", "-d", "blog"]), "undeploy\n")
        .await;
    result.unwrap();
    assert!(output.contains("Type \"blog\" to confirm"));
    assert!(output.contains("Undeploy cancelled."));
    site.assert_read_only();
}

#[tokio::test]
async fn manifest_only_delete_uses_all_trusted_relays_and_accepts_partial_success() {
    let hinted = MockRelay::start(vec![]).await;
    let root = manifest(
        None,
        json!([["relay", hinted.url()], ["path", "/one", "one"]]),
    )
    .await;
    let site = Site::start(vec![root.clone()]).await;
    site.endpoints.relay.reject("policy");
    let args = site.args(&["delete", "--created-at", "1700000001"]);
    let before = crate::now();
    let (result, output) = site.invoke(args, "Y\n").await;
    result.unwrap();
    assert!(output.contains("Successfully deleted root site from relays"));
    assert!(output.contains(RELAY_NOTE));
    assert!(!output.contains("Blossom Servers"));
    assert!(site.requests().is_empty());
    let published = hinted.published();
    assert_eq!(published.len(), 1);
    let signed = &published[0];
    assert!(site.published().contains(signed));
    assert_eq!(signed.pubkey, root.pubkey);
    assert!(relay::verify(signed));
    assert_eq!(signed.kind, 5);
    assert!((before..=crate::now()).contains(&signed.created_at));
    assert_eq!(json!(signed.tags), expected_tags(&root));
}

#[tokio::test]
async fn delete_publishes_first_and_reuses_batch_authorizations_across_servers() {
    let mut tags: Vec<Value> = (0..21)
        .map(|i| json!(["path", format!("/{i}"), format!("hash{i}")]))
        .collect();
    tags.push(json!(["path", "/alias", "hash0"]));
    let event = manifest(Some("blog"), Value::Array(tags)).await;
    let site = Site::start(vec![event.clone()]).await;
    let servers = format!(" {}/one/, , {}/two ", site.server, site.server);
    let args = site.args(&[
        "delete",
        "-d",
        "blog",
        "--include-blobs",
        "-y",
        "-s",
        &servers,
    ]);
    let (result, output) = site.invoke(args, "").await;
    result.unwrap();
    assert!(output.contains("This will delete named site \"blog\" (22 files):"));
    assert!(output.contains("Found 21 unique blobs to delete"));
    assert!(output.contains("42 blobs deleted"));
    assert!(!output.contains("deletions failed"));
    assert!(!output.contains("Are you sure"));
    let requests = site.requests();
    assert_eq!(requests.len(), 42);
    for (i, request) in requests.iter().enumerate() {
        assert_eq!(request.server, if i < 21 { "one" } else { "two" });
        assert_eq!(request.hash, format!("hash{}", i % 21));
        assert!(request.published_first);
        let auth = &request.authorization;
        assert_eq!(
            auth,
            &requests[if i % 21 == 20 { 20 } else { 0 }].authorization
        );
        assert_eq!(auth.pubkey, event.pubkey);
        assert!(relay::verify(auth));
        assert_eq!(auth.kind, 24242);
        assert_eq!(auth.content, "Delete blobs via nsyte");
        assert_eq!(auth.tag("t"), Some("delete"));
        assert_eq!(
            auth.tag("expiration").unwrap(),
            (auth.created_at + 3600).to_string()
        );
        assert!(auth.values("x").contains(&request.hash));
        assert_eq!(auth.values("x").len(), if i % 21 == 20 { 1 } else { 20 });
    }
    assert_eq!(json!(site.published()[0].tags), expected_tags(&event));
}

#[tokio::test]
async fn undeploy_removes_blobs_first_and_reports_each_failure_without_aborting() {
    let event = manifest(
        Some("blog"),
        json!([
            ["path", "/one", "0123456789"],
            ["path", "/alias", "0123456789"],
            ["path", "/missing", "missing"],
            ["path", "/denied", "denied"],
            ["path", "/busy", "busy"],
            ["path", "/unsafe", "../unsafe"]
        ]),
    )
    .await;
    let site = Site::start(vec![event.clone()]).await;
    let (result, output) = site
        .invoke(site.args(&["undeploy", "-d", "blog"]), "blog\n")
        .await;
    result.unwrap();
    assert!(output.contains(
        "This will delete 5 blobs from 1 servers and remove the site manifest from 1 relays."
    ));
    assert!(output.contains("✓ Deleted 01234567..."));
    assert!(output.contains("- Not found missing..."));
    assert!(output.contains("✗ Failed to delete denied... (403: access denied)"));
    assert!(output.contains("✗ Failed to delete busy... (503)"));
    assert!(output.contains("✗ Error deleting ../unsaf..."));
    assert!(output.contains("✓ 1 blobs deleted"));
    assert!(output.contains("✗ 3 deletions failed"));
    assert!(output.contains("Results\n✓ Successfully removed named site \"blog\" from relays"));
    assert!(output.contains(RELAY_NOTE));
    let requests = site.requests();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        assert!(!request.published_first);
        assert_eq!(
            request.authorization.content,
            "Delete blobs via nsyte undeploy"
        );
    }
    assert_eq!(json!(site.published()[0].tags), expected_tags(&event));
}

#[tokio::test]
async fn relay_rejection_controls_exit_code_even_when_blob_is_already_absent() {
    for command in [
        &["delete", "--include-blobs", "-y"][..],
        &["undeploy", "-y"],
    ] {
        let event = manifest(None, json!([["path", "/one", "missing"]])).await;
        let site = Site::start(vec![event]).await;
        site.endpoints.relay.reject("rejected");
        let (result, output) = site.invoke(site.args(command), "").await;
        assert_exit_one(result);
        assert!(output.contains("Failed to publish delete event to some or all relays"));
        assert!(output.contains("- Not found missing..."));
        assert!(!output.contains("deletions failed"));
        assert!(!output.contains("blobs deleted"));
        assert_eq!(output.contains(RELAY_NOTE), command[0] == "undeploy");
        assert_eq!(site.requests().len(), 1);
    }
}

#[tokio::test]
async fn empty_hashes_or_servers_leave_the_manifest_request_intact() {
    let root = manifest(None, json!([["path", "/missing"], ["path"]])).await;
    let named = manifest(Some("blog"), json!([])).await;
    let site = Site::start(vec![root, named]).await;
    for (command, empty_hashes, no_servers) in [
        (
            vec!["delete", "-y", "--include-blobs"],
            "No blob hashes found in events.",
            "",
        ),
        (
            vec!["delete", "-y", "--include-blobs", "-d", "blog"],
            "No blob hashes found in manifest.",
            "No blossom servers configured for blob deletion.",
        ),
        (
            vec!["undeploy", "-y"],
            "No blob hashes found in manifest. Skipping blob deletion.",
            "No blossom servers configured. Skipping blob deletion.",
        ),
    ] {
        let args = site.args(&command);
        let (result, output) = site.invoke(args.clone(), "").await;
        result.unwrap();
        assert!(output.contains(empty_hashes));
        let (result, output) = site.invoke(args.with("servers", ","), "").await;
        result.unwrap();
        if no_servers.is_empty() {
            assert!(!output.contains("No blossom servers"));
        } else {
            assert!(output.contains(no_servers));
        }
    }
    assert!(site.requests().is_empty());
    assert_eq!(site.published().len(), 6);
}

/// A pipeline can close its reader between any two messages or during a
/// prompt flush. Count each formatted message as one write, regardless of ANSI.
#[derive(Default)]
struct Pipe {
    close_at: Option<usize>,
    operations: usize,
    received: Vec<u8>,
}

impl Pipe {
    fn check(&mut self) -> io::Result<()> {
        self.operations += 1;
        if Some(self.operations) == self.close_at {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

impl Write for Pipe {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.received.extend_from_slice(data);
        Ok(data.len())
    }

    fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> io::Result<()> {
        self.write_all(args.to_string().as_bytes())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()
    }
}

#[tokio::test]
async fn closed_output_stops_before_the_next_destructive_step() {
    let named = manifest(
        Some("blog"),
        json!([
            ["path", "/a", "one"],
            ["path", "/b", "denied"],
            ["path", "/c", "one"],
            ["path", "/d", "one"],
            ["path", "/e", "one"],
            ["path", "/f", "one"]
        ]),
    )
    .await;
    let site = Site::start(vec![named, manifest(None, json!([])).await]).await;
    let delete = site.args(&["delete", "-d", "blog", "--include-blobs"]);
    let undeploy = site.args(&["undeploy", "-d", "blog"]);
    let preview = delete
        .with("dry-run", "true")
        .with("dry-run-output", site.dir.path().to_str().unwrap());
    // Start with a complete transcript, then interrupt it at each write.
    // A buffered affirmative answer can't authorize an invisible prompt.
    for (args, reply, reject) in [
        (site.args(&["delete", "--include-blobs"]), "n\n", false),
        (site.args(&["undeploy"]), "undeploy\n", false),
        (delete.clone(), "invalid\ny\n", false),
        (undeploy.clone(), "blog\n", false),
        (preview, "", false),
        (undeploy.with("servers", ","), "blog\n", false),
        (delete.with("servers", ","), "y\n", false),
        (delete, "yes\n", true),
    ] {
        if reject {
            site.endpoints.relay.reject("policy");
        }
        let mut complete = Pipe::default();
        let result = execute(&args, Some(&mut reply.as_bytes()), &mut complete).await;
        relay::close().await;
        if reject {
            assert_exit_one(result);
        } else {
            result.unwrap();
        }
        for close_at in 1..=complete.operations {
            let publications = site.published().len();
            let requests = site.requests().len();
            let mut pipe = Pipe {
                close_at: Some(close_at),
                ..Pipe::default()
            };
            let result = execute(&args, Some(&mut reply.as_bytes()), &mut pipe).await;
            relay::close().await;
            let error = result.unwrap_err().downcast::<io::Error>().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            let visible = text(pipe.received);
            if !visible.contains("Publishing delete event to relays...") {
                assert_eq!(site.published().len(), publications);
            }
            if !visible.contains("Deleting from http://") {
                assert_eq!(site.requests().len(), requests);
            }
        }
    }
}

#[tokio::test]
async fn refusing_remote_signatures_cannot_publish_or_delete_blobs() {
    let site = Site::start(vec![]).await;
    let args = site.args(&["undeploy", "--yes"]);
    let settings = config::load(&args).unwrap();
    let target = Target::new(&args, &settings);
    auth::with_rejecting_bunker(2, async |url| {
        let signer = auth::from_secret(&url).await.unwrap();
        let event = Event {
            id: "ab".repeat(32),
            kind: 15128,
            pubkey: signer.pubkey().into(),
            ..Event::default()
        };
        let mut output = Vec::new();
        let hashes = ["cd".repeat(32)];
        let auth_error = target
            .remove_blobs(&mut output, &signer, &hashes)
            .await
            .unwrap_err();
        assert_eq!(auth_error.to_string(), "request rejected");
        let deletion_error = target
            .publish(&mut output, &signer, &event, &settings.relays)
            .await
            .unwrap_err();
        assert_eq!(deletion_error.to_string(), "request rejected");
        let output = text(output);
        assert!(!output.contains("Publishing delete event"));
        assert!(!output.contains("Deleting from http://"));
    })
    .await;
    site.assert_read_only();
}

#[tokio::test]
async fn unwritable_preview_destination_never_falls_through_to_real_removal() {
    let root = manifest(None, json!([["path", "/index", "one"]])).await;
    let site = Site::start(vec![root]).await;
    let args = site.args(&["undeploy", "--dry-run", "--yes"]);
    let args = args.with("dry-run-output", args.get("config").unwrap());
    let (result, output) = site.invoke(args, "undeploy\n").await;
    assert!(result.is_err());
    assert!(!output.contains("Publishing delete event"));
    site.assert_read_only();
}
