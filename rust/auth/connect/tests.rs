use futures_util::{SinkExt, StreamExt};
use rustic_applesauce::{
    Event as WireEvent, EventTemplate,
    signers::{NOSTR_CONNECT_KIND, parse_nostr_connect_uri, verify_event},
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

use super::*;
use crate::{Template, auth::from_secret};

type Socket = WebSocketStream<TcpStream>;

/// One NIP-01 loopback socket with an independent NIP-46 service key and user key.
/// Inspects each decrypted request and sends signed replies through the real relay pool.
struct Bunker {
    listener: TcpListener,
    remote: PrivateKeySigner,
    user: PrivateKeySigner,
    pairing: Option<String>,
}

enum Step {
    Connect(&'static str),
    GetKey,
    Sign,
    SignChanged,
    Reject(&'static str),
    Ignore(&'static str),
    Logout,
}

impl Bunker {
    async fn start() -> Self {
        Self {
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            remote: PrivateKeySigner::new(),
            user: PrivateKeySigner::new(),
            pairing: None,
        }
    }

    fn relay(&self) -> String {
        format!("ws://{}/", self.listener.local_addr().unwrap())
    }

    fn link(&self) -> String {
        format!(
            "bunker://{}?relay={}&secret=one%20use",
            self.remote.public_key(),
            self.relay()
        )
    }

    fn saved(&self) -> BunkerInfo {
        BunkerInfo {
            pubkey: self.remote.public_key(),
            relays: vec![self.relay()],
            local_key: PrivateKeySigner::new().secret_key_hex(),
            secret: Some("do not replay".into()),
        }
    }

    async fn receive(socket: &mut Socket) -> Value {
        let frame = socket.next().await.unwrap().unwrap();
        serde_json::from_slice(&frame.into_data()).unwrap()
    }

    async fn send(socket: &mut Socket, value: Value) {
        socket
            .send(Message::Text(value.to_string().into()))
            .await
            .unwrap();
    }

    async fn reply(&self, socket: &mut Socket, sub: &Value, client: &str, payload: Value) {
        let content = self
            .remote
            .nip44_encrypt(client, &payload.to_string())
            .await
            .unwrap();
        let event = self
            .remote
            .sign_event(EventTemplate {
                kind: NOSTR_CONNECT_KIND,
                created_at: nostr::Timestamp::now().as_secs(),
                tags: vec![vec!["p".into(), client.to_owned()]],
                content,
            })
            .await
            .unwrap();
        Self::send(socket, json!(["EVENT", sub, event])).await;
    }

    async fn serve(&self, steps: Vec<Step>) -> Socket {
        let mut ws = accept_async(self.listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let req = Self::receive(&mut ws).await;
        assert_eq!(req[0], "REQ");
        assert_eq!(req[2]["kinds"], json!([NOSTR_CONNECT_KIND]));
        let client = req[2]["#p"][0].as_str().unwrap();
        let sub = &req[1];

        if let Some(proof) = &self.pairing {
            // A stale or unrelated response cannot establish the pairing.
            for token in ["wrong proof", proof.as_str()] {
                self.reply(&mut ws, sub, client, json!({"id":"pair","result":token}))
                    .await;
            }
        }

        for step in steps {
            let frame = Self::receive(&mut ws).await;
            assert_eq!(frame[0], "EVENT");
            let event: WireEvent = serde_json::from_value(frame[1].clone()).unwrap();
            assert!(verify_event(&event));
            assert_eq!(event.kind, NOSTR_CONNECT_KIND);
            assert_eq!(event.pubkey, client);
            assert!(event.has_tag_value("p", &self.remote.public_key()));
            Self::send(&mut ws, json!(["OK", event.id, true, ""])).await;

            let body = self
                .remote
                .nip44_decrypt(client, &event.content)
                .await
                .unwrap();
            let rpc: Value = serde_json::from_str(&body).unwrap();
            let result = match step {
                Step::Connect(token) => {
                    assert_eq!(rpc["method"], "connect");
                    assert_eq!(rpc["params"], json!([self.remote.public_key(), token, ""]));
                    "ack".to_owned()
                }
                Step::GetKey => {
                    assert_eq!(rpc["method"], "get_public_key");
                    self.user.public_key()
                }
                Step::Sign | Step::SignChanged => {
                    assert_eq!(rpc["method"], "sign_event");
                    let mut template: EventTemplate =
                        serde_json::from_str(rpc["params"][0].as_str().unwrap()).unwrap();
                    if matches!(step, Step::SignChanged) {
                        template.content.push_str("edited");
                    }
                    serde_json::to_string(&self.user.sign_event(template).await.unwrap()).unwrap()
                }
                Step::Ignore(method) => {
                    assert_eq!(rpc["method"], method);
                    // The loopback server saw a valid request. Advance the test clock
                    // past the app deadline without making the suite wait 30 seconds.
                    tokio::time::pause();
                    tokio::time::advance(RECONNECT_LIMIT + Duration::from_secs(1)).await;
                    tokio::time::resume();
                    continue;
                }
                Step::Reject(method) => {
                    assert_eq!(rpc["method"], method);
                    self.reply(
                        &mut ws,
                        sub,
                        client,
                        json!({
                            "id": rpc["id"], "error": "Signing denied by test user"
                        }),
                    )
                    .await;
                    continue;
                }
                Step::Logout => {
                    assert_eq!(rpc["method"], "logout");
                    "ack".to_owned()
                }
            };
            self.reply(
                &mut ws,
                sub,
                client,
                json!({"id":rpc["id"], "result":result}),
            )
            .await;
        }
        // Keep the connection alive until the pool consumes the final response.
        ws
    }

    async fn run<T>(&self, steps: Vec<Step>, work: impl Future<Output = T>) -> T {
        let limit = if matches!(steps.last(), Some(Step::Ignore(_))) {
            RECONNECT_LIMIT + Duration::from_secs(8)
        } else {
            Duration::from_secs(8)
        };
        let (socket, result) = timeout(limit, async { tokio::join!(self.serve(steps), work) })
            .await
            .expect("loopback NIP-46 exchange stalled");
        drop(socket);
        relay::close().await;
        result
    }
}

#[tokio::test]
async fn url_connection_signs_a_large_manifest_and_rejects_modified_templates() {
    let bunker = Bunker::start().await;
    bunker
        .run(
            vec![
                Step::Connect("one use"),
                Step::GetKey,
                Step::Sign,
                Step::SignChanged,
            ],
            async {
                let signer = from_secret(&bunker.link()).await.unwrap();
                assert_eq!(signer.pubkey(), bunker.user.public_key());
                assert_eq!(signer.remote(), Some(bunker.remote.public_key()));
                let saved = decode_nbunksec(&signer.nbunksec().unwrap()).unwrap();
                assert_eq!(saved.pubkey, bunker.remote.public_key());
                assert_eq!(saved.relays, [bunker.relay()]);
                assert!(saved.secret.is_none());
                let template = Template {
                    kind: 35128,
                    created_at: 1700000000,
                    tags: (0..1117)
                        .map(|i| {
                            vec![
                                "path".to_owned(),
                                format!("/static/a/long/path/to/assets/bundles/{i}.js"),
                                "0a".repeat(32),
                            ]
                        })
                        .collect(),
                    content: String::new(),
                };
                assert!(serde_json::to_vec(&template).unwrap().len() > 131_072);
                let signed = signer.clone().sign(&template).await.unwrap();
                assert_eq!(signed.pubkey, bunker.user.public_key());
                assert_eq!(signed.template(), template);
                assert!(relay::verify(&signed));
                let bad = signer.sign(&Template::default()).await.unwrap_err();
                assert!(bad.to_string().contains("does not match"));
            },
        )
        .await;
}

const CHILD: &str = "NSYTE_AUTH_UNIT_CHILD";

/// Use an isolated encrypted credential store without mutating other tests' environment.
fn storage_child(test: &str, home: &std::path::Path, input: &[u8]) -> Result<()> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .current_dir(home.parent().unwrap())
        .args(["--exact", &format!("auth::connect::tests::{test}")])
        .env("NSYTE_TEST_MODE", "true")
        .env("NSYTE_FORCE_ENCRYPTED_STORAGE", "true")
        .env("NSYTE_DISCOVERY_RELAYS", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in [CHILD, "HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(name, home);
    }
    let mut child = command.spawn()?;
    child.stdin.take().unwrap().write_all(input)?;
    let output = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{stderr}"
    );
    let dummy = "11".repeat(32);
    assert!(!stdout.contains(&dummy) && !stderr.contains(&dummy));
    Ok(())
}

#[tokio::test]
async fn imported_sessions_keep_the_client_key_even_if_storage_fails() -> Result<()> {
    let Some(home) = std::env::var_os(CHILD) else {
        let dir = tempfile::tempdir()?;
        let test = "imported_sessions_keep_the_client_key_even_if_storage_fails";
        let blocked = dir.path().join("not-a-directory");
        std::fs::write(&blocked, "unwritable credential store")?;
        storage_child(test, &blocked, b"")?;
        return storage_child(test, &dir.path().join("home"), b"");
    };
    assert_eq!(std::env::var("NSYTE_TEST_MODE")?, "true");
    let service = Bunker::start().await;
    let mut info = service.saved();
    let input = encode_nbunksec(&info)?;
    info.secret = None;
    let expected = encode_nbunksec(&info)?;
    let signer = service
        .run(vec![Step::Connect(""), Step::GetKey], from_secret(&input))
        .await?;
    assert_eq!(signer.pubkey(), service.user.public_key());
    assert_eq!(signer.nbunksec()?, expected);
    let stored = bunker::lookup(&info.pubkey).await;
    if std::path::Path::new(&home).is_file() {
        assert!(stored.is_err());
    } else {
        assert_eq!(stored?, Some(expected));
    }
    Ok(())
}

#[tokio::test]
async fn logout_reconnects_then_notifies_the_peer_and_ignores_invalid_inputs() {
    assert!(!logout("malformed").await);
    let bunker = Bunker::start().await;
    let input = encode_nbunksec(&bunker.saved()).unwrap();
    assert!(
        bunker
            .run(vec![Step::Connect(""), Step::Logout], logout(&input))
            .await
    );
}

#[tokio::test]
async fn an_unresponsive_relay_does_not_hold_up_logout() {
    let bunker = Bunker::start().await;
    let input = encode_nbunksec(&bunker.saved()).unwrap();
    let start = tokio::time::Instant::now();
    assert!(!bunker.run(vec![], logout(&input)).await);
    assert!(start.elapsed() >= LOGOUT_LIMIT);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn qr_pairing_requests_all_nsyte_permissions_and_resolves_the_actual_author() {
    let mut bunker = Bunker::start().await;
    let client = pairing_client("nsyte", &[bunker.relay()]).await.unwrap();
    assert!(session(&client).is_err());
    let uri = parse_nostr_connect_uri(&client.get_nostr_connect_uri().unwrap()).unwrap();
    assert_eq!(uri.client, client.client_pubkey());
    assert_eq!(uri.relays, [bunker.relay()]);
    let meta = uri.metadata.unwrap();
    assert_eq!(meta.name.as_deref(), Some("nsyte"));
    assert_eq!(
        meta.permissions.unwrap(),
        [
            "get_public_key",
            "sign_event:0",
            "sign_event:10002",
            "sign_event:10063",
            "sign_event:24242",
            "sign_event:31990",
            "sign_event:15128",
            "sign_event:35128",
            "sign_event:5128",
            "sign_event:5",
        ]
    );
    bunker.pairing = Some(uri.connect_secret);
    let signer = bunker
        .run(vec![Step::GetKey], pair(client, PAIRING_LIMIT))
        .await
        .unwrap();
    assert_eq!(signer.pubkey(), bunker.user.public_key());
    assert_eq!(signer.remote(), Some(bunker.remote.public_key()));
}

#[tokio::test]
async fn pairing_rejects_missing_relays_and_restores_the_terminal_after_a_timeout() {
    assert!(initiate_nostr_connect("nsyte", &[]).await.is_err());
    let bunker = Bunker::start().await;
    let client = pairing_client("nsyte", &[bunker.relay()]).await.unwrap();
    let error = bunker
        .run(vec![], pair(client, Duration::from_millis(300)))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Connection timed out"));
}

#[tokio::test]
async fn pairing_deadline_includes_a_stalled_websocket_handshake() {
    let service = Bunker::start().await;
    let client = pairing_client("nsyte", &[service.relay()]).await.unwrap();
    let pending = tokio::spawn(pair(client, Duration::from_secs(2)));
    let _socket = timeout(Duration::from_secs(5), service.listener.accept())
        .await
        .unwrap()
        .unwrap();
    // TCP is connected, but the relay never completes the WebSocket upgrade.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3)).await;
    let error = timeout(Duration::from_secs(1), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    tokio::time::resume();
    assert_eq!(error.to_string(), "Connection timed out after 2 seconds");
    relay::close().await;
}

#[test]
fn qr_rendering_uses_half_blocks_copyable_fallback_and_conditional_terminal_cleanup() {
    let message = pairing_message("nostrconnect://test");
    assert!(message.contains('█'));
    assert!(message.contains("Or copy-paste this URI: nostrconnect://test"));
    assert!(message.contains("timeout in 120s"));
    let fallback = pairing_message(&"x".repeat(5000));
    assert!(fallback.contains("Please copy the URI manually."));
    assert_eq!(clear_message(2, false, false), "");
    assert_eq!(clear_message(2, true, true), "");
    assert_eq!(
        clear_message(2, true, false),
        "\x1b[2A\x1b[2K\x1b[B\x1b[2K\x1b[B\x1b[2A"
    );
}

#[tokio::test]
async fn authorization_challenges_only_accept_web_urls_without_credentials() {
    for bad in [
        "bad",
        "file:///test",
        "https://user:test@example.test",
        "https://:token@bunker.test/authorize",
    ] {
        assert!(approval_url(bad).is_err());
    }
    assert!(approval_url("https://bunker.test/authorize?id=1").is_ok());
    let auth = auth_handler(false);
    assert_eq!(
        auth("file:///bad".into()).await,
        Err(SignerError::InvalidData)
    );
    let url = "https://bunker.test/authorize";
    assert_eq!(auth(url.into()).await, Err(SignerError::Rejected));
    assert!(auth_handler(true)(url.into()).await.is_ok());
}

/// Supply a single-use invitation to a real NIP-46 client in another command test.
pub(crate) async fn with_test_bunker<T>(run: impl AsyncFnOnce(String) -> T) -> T {
    let bunker = Bunker::start().await;
    bunker
        .run(
            vec![Step::Connect("one use"), Step::GetKey],
            run(bunker.link()),
        )
        .await
}

#[tokio::test]
async fn prompted_url_checks_author_without_consuming_the_invitation_twice() {
    crate::auth::with_test_bunker(async |url| {
        let config = crate::Config {
            bunker_pubkey: Some("ee".repeat(32)),
            ..Default::default()
        };
        let args = crate::Args::default().with("prompt-sec", "true");
        let mut responses = [url, "yes".into()].into_iter();
        let checked =
            crate::auth::prompt::resolve(&args, &config, &mut |_, _| Ok(responses.next().unwrap()))
                .await
                .unwrap();
        let signer = crate::auth::signer_from_input(checked, &config)
            .await
            .unwrap();
        assert!(signer.remote().is_some());
    })
    .await;
}

/// Supply a connected NIP-46 peer that refuses each requested signature.
pub(crate) async fn with_rejecting_bunker<T>(
    sign_count: usize,
    run: impl AsyncFnOnce(String) -> T,
) -> T {
    let bunker = Bunker::start().await;
    let mut steps = vec![Step::Connect("one use"), Step::GetKey];
    steps.extend((0..sign_count).map(|_| Step::Reject("sign_event")));
    bunker.run(steps, run(bunker.link())).await
}

#[tokio::test]
async fn authenticated_remote_rejections_do_not_leak_the_response_body() {
    crate::auth::with_rejecting_bunker(1, async |url| {
        let signer = from_secret(&url).await.unwrap();
        let err = signer.sign(&Template::default()).await.unwrap_err();
        assert_eq!(err.to_string(), "request rejected");
    })
    .await;
}

#[tokio::test]
async fn waiting_for_a_mobile_signer_can_be_cancelled_before_the_deadline() {
    let bunker = Bunker::start().await;
    let relay = bunker.relay();
    let pending =
        tokio::spawn(async move { crate::auth::initiate_nostr_connect("nsyte", &[relay]).await });
    let _socket = timeout(Duration::from_secs(5), bunker.serve(vec![]))
        .await
        .unwrap();
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    relay::close().await;
}

/// Test the environment-dependent APIs with fresh storage and a real input
/// pipe, without changing global process state under other parallel tests.
#[tokio::test]
async fn prompted_and_stored_credentials_in_a_private_home() -> Result<()> {
    use crate::{Args, Config, auth};
    use std::env;

    if let Some(home) = env::var_os(CHILD) {
        assert_eq!(env::var_os("HOME"), Some(home));
        assert_eq!(env::var("NSYTE_TEST_MODE")?, "true");
        let service = Bunker::start().await;
        let info = service.saved();
        let unpaired = pairing_client("nsyte", &info.relays).await?;
        assert!(save_session(&unpaired).await.is_err());
        let config = Config {
            bunker_pubkey: Some(info.pubkey.clone()),
            ..Default::default()
        };
        let prompt = Args::default().with("prompt-sec", "true");
        assert_eq!(auth::secret(&prompt, &config).await?, Some("11".repeat(32)));
        assert!(auth::secret(&prompt, &config).await.is_err());
        assert!(
            auth::signer(&prompt, &config)
                .await
                .unwrap_err()
                .is::<crate::Exit>()
        );

        let args = Args::default();
        let missing = auth::signer(&args, &config).await.unwrap_err();
        assert!(missing.to_string().contains("No stored bunker"));
        bunker::store(&encode_nbunksec(&info)?).await?;
        let signer = service
            .run(
                vec![Step::Connect(""), Step::GetKey],
                auth::signer(&args, &config),
            )
            .await?;
        assert_eq!(signer.pubkey(), service.user.public_key());
        assert_eq!(
            bunker::lookup(&info.pubkey).await?,
            Some(signer.nbunksec()?)
        );
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    let dummy = "11".repeat(32);
    let input = format!("{dummy}\ny\nx\nx\nx\n{dummy}\nn\n");
    storage_child(
        "prompted_and_stored_credentials_in_a_private_home",
        &dir.path().join("home"),
        input.as_bytes(),
    )
}

#[tokio::test]
async fn malformed_saved_sessions_fail_before_opening_a_connection() {
    let service = Bunker::start().await;
    let mut invalid = service.saved();
    invalid.local_key = "00".repeat(32);
    let credential = encode_nbunksec(&invalid).unwrap();
    let err = reconnect(&credential).await.err().unwrap();
    assert_eq!(err.to_string(), "invalid private key");
    let mut invalid = service.saved();
    invalid.relays = vec!["https://invalid.test".to_owned()];
    let credential = encode_nbunksec(&invalid).unwrap();
    assert!(reconnect(&credential).await.is_err());
    relay::close().await;
}

#[tokio::test]
async fn a_denied_invitation_or_user_key_cannot_create_a_signer() {
    for steps in [
        vec![Step::Reject("connect")],
        vec![Step::Connect("one use"), Step::Reject("get_public_key")],
    ] {
        let service = Bunker::start().await;
        let error = service
            .run(steps, from_url(&service.link()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("request rejected"));
        assert!(!format!("{error:#}").contains("Signing denied by test user"));
    }
    let service = Bunker::start().await;
    let saved = encode_nbunksec(&service.saved()).unwrap();
    assert!(
        service
            .run(vec![Step::Reject("connect")], reconnect(&saved))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn saved_bunker_reconnect_and_user_identity_requests_have_thirty_second_deadlines() {
    let service = Bunker::start().await;
    let saved = encode_nbunksec(&service.saved()).unwrap();
    let error = service
        .run(vec![Step::Ignore("connect")], reconnect(&saved))
        .await
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "Bunker connection timeout after 30s");
    let service = Bunker::start().await;
    let error = service
        .run(
            vec![Step::Connect("one use"), Step::Ignore("get_public_key")],
            from_url(&service.link()),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "signer.getPublicKey() timed out after 30 seconds"
    );
}

#[test]
fn invitations_propagate_pool_setup_errors_without_a_tokio_runtime() {
    use futures_util::FutureExt;
    let key = PrivateKeySigner::new().public_key();
    let uri = format!("bunker://{key}?relay=ws://127.0.0.1:0/&secret=private-token");
    let err = from_url(&uri).now_or_never().unwrap().unwrap_err();
    assert!(err.is::<tokio::runtime::TryCurrentError>());
    assert!(!format!("{err:?}").contains("private-token"));
}

#[tokio::test]
async fn pairing_propagates_subscription_setup_and_stream_failures() {
    use signers::{NostrConnectionMethodsOptions, get_connection_methods};
    for before_listening in [true, false] {
        let options = NostrConnectionMethodsOptions {
            pool: Some(relay::signer_pool().await.unwrap()),
            subscription_method: Some(Arc::new(move |_, _| {
                if before_listening {
                    return Err(SignerError::Unavailable);
                }
                Ok(Box::pin(futures_util::stream::iter([Err(
                    SignerError::Unavailable,
                )])))
            })),
            ..Default::default()
        };
        let pool = get_connection_methods(options, None).unwrap();
        let client = NostrConnectSigner::new(
            pool,
            NostrConnectSignerOptions {
                relays: vec!["ws://127.0.0.1:0/".into()],
                ..Default::default()
            },
        )
        .unwrap();
        let err = pair(client, Duration::from_secs(1)).await.unwrap_err();
        assert!(err.is::<SignerError>(), "{err:?}");
    }
    relay::close().await;
}
