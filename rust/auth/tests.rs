use std::collections::VecDeque;

use nostr::{SecretKey, ToBech32};

use super::*;
use crate::{Exit, relay};

fn hex_key() -> String {
    "a1".repeat(32)
}

fn nsec() -> String {
    SecretKey::from_hex(&hex_key())
        .unwrap()
        .to_bech32()
        .unwrap()
}

fn prompt_args() -> Args {
    Args::default().with("prompt-sec", "true")
}

#[test]
fn detects_formats_before_validating_credentials() {
    for (value, format) in [
        (" nsec1invalid\n", Some("nsec")),
        ("nbunksec1invalid", Some("nbunksec")),
        ("\tbunker://example", Some("bunker-url")),
        (&hex_key().to_uppercase(), Some("hex")),
        (&nsec().to_uppercase(), Some("nsec")),
        ("NSEC1INVALID", None),
        ("npub1invalid", None),
        ("nbunksec", None),
        ("", None),
        (&"1".repeat(63), None),
        (&"1".repeat(65), None),
        (&"g".repeat(64), None),
        (&"ä".repeat(32), None),
    ] {
        assert_eq!(detect_secret(value), format);
    }
}

#[tokio::test]
async fn hex_and_nsec_sign_identical_templates_with_verifiable_signatures() {
    let signer = from_secret(&format!("  {} \n", hex_key())).await.unwrap();
    let signer2 = from_secret(&nsec()).await.unwrap();
    let author = signer.pubkey();
    assert_eq!(author, signer2.pubkey());
    assert_eq!(
        author,
        from_secret(&nsec().to_uppercase()).await.unwrap().pubkey()
    );
    assert_eq!(author.len(), 64);
    assert!(!format!("{signer:?}").contains(&hex_key()));
    assert_eq!(signer.remote(), None);
    assert!(signer.nbunksec().is_err());
    let template = Template {
        kind: 35128,
        created_at: 1700000000,
        tags: vec![
            vec!["d".into(), "café".into()],
            vec!["path".into(), "/a".into(), "abc".into()],
            vec!["path".into(), "/a".into(), "abc".into()],
        ],
        content: "slashes /, backslash \\, newline\n and \"quotes\"".into(),
    };
    let event = signer.sign(&template).await.unwrap();
    assert_eq!(event.pubkey, author);
    assert_eq!(event.template(), template);
    assert!(relay::verify(&event));
    assert_eq!(event.id, signer2.clone().sign(&template).await.unwrap().id);

    let malformed = Template {
        tags: vec![vec![]],
        ..template
    };
    assert!(signer.sign(&malformed).await.is_err());
}

#[tokio::test]
async fn explicit_credentials_override_prompt_and_stored_account() {
    let config = Config {
        bunker_pubkey: Some("ee".repeat(32)),
        ..Config::default()
    };
    let args = prompt_args().with("sec", hex_key());
    assert_eq!(secret(&args, &config).await.unwrap(), Some(hex_key()));
    assert_eq!(
        signer(&args, &config).await.unwrap().pubkey(),
        from_secret(&nsec()).await.unwrap().pubkey()
    );
    assert!(secret(&Args::default(), &config).await.unwrap().is_none());
    let error = signer(&Args::default(), &Config::default())
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with("No signing method provided."));
}

#[tokio::test]
async fn invalid_credentials_do_not_leak_in_diagnostics_or_fall_back_to_a_different_key() {
    let config = Config {
        bunker_pubkey: Some("ee".repeat(32)),
        ..Config::default()
    };
    for bad in [
        "nsec1garbage",
        "nbunksec1test",
        "bunker://bad",
        &"0".repeat(64),
    ] {
        let args = Args::default().with("sec", bad);
        let error = signer(&args, &config).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Failed to use secret from --sec parameter."
        );
        assert!(!format!("{error:?}").contains(bad));
    }
    let invalid = "PRIVATE-VALUE";
    assert_eq!(
        from_secret(invalid).await.unwrap_err().to_string(),
        INVALID_SECRET
    );
    let args = Args::default().with("sec", invalid);
    assert_eq!(
        signer(&args, &config).await.unwrap_err().to_string(),
        INVALID_SECRET
    );
}

#[tokio::test]
async fn stored_account_errors_distinguish_missing_invalid_and_unavailable_sessions() {
    let key = "ef".repeat(32);
    let missing = stored(&key, Ok(None)).await.unwrap_err();
    assert_eq!(
        missing.to_string(),
        format!("No stored bunker found for pubkey {key}. Please re-authenticate.")
    );
    let invalid = stored(&key, Ok(Some("broken".into()))).await.unwrap_err();
    assert!(
        invalid
            .to_string()
            .starts_with("Failed to use stored bunker from config: Failed to decode")
    );
    let unavailable = stored(&key, Err(anyhow!("keychain locked")))
        .await
        .unwrap_err();
    assert_eq!(
        unavailable.to_string(),
        "Failed to use stored bunker from config: keychain locked"
    );
}

fn answers(items: &[(&str, bool)]) -> impl FnMut(&str, bool) -> Result<String> + use<> {
    let mut queue: VecDeque<_> = items
        .iter()
        .map(|(s, hidden)| (s.to_string(), *hidden))
        .collect();
    move |prompt, hidden| {
        let (answer, is_secret) = queue.pop_front().expect("unexpected prompt");
        assert_eq!(hidden, is_secret);
        assert!(prompt.contains(if hidden { "nsec" } else { "Continue anyway?" }));
        Ok(answer)
    }
}

#[tokio::test]
async fn prompt_retries_at_most_three_times_and_trims_input() {
    let args = prompt_args();
    let cfg = Config::default();
    let input = prompt::resolve(
        &args,
        &cfg,
        &mut answers(&[
            ("", true),
            ("bad", true),
            (&format!("  {}\n", nsec()), true),
        ]),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(input.0, nsec());
    assert!(input.1.is_none());
    let err = prompt::resolve(&args, &cfg, &mut answers(&[("bad", true); 3]))
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Failed to read a valid secret after 3 attempts."
    );
    let err = prompt::resolve(&args, &cfg, &mut |_, _| bail!("read error"))
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "read error");
}

#[tokio::test]
async fn empty_secret_and_project_key_allow_prompting_without_an_account_check() {
    let args = prompt_args().with("sec", "");
    let config = Config {
        bunker_pubkey: Some(String::new()),
        ..Config::default()
    };
    let (secret, checked) = prompt::resolve(&args, &config, &mut answers(&[(&nsec(), true)]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(secret, nsec());
    assert!(checked.is_none());
}

#[tokio::test]
async fn prompt_requires_explicit_consent_to_change_account_and_reuses_checked_signer() {
    let args = prompt_args();
    let config = Config {
        bunker_pubkey: Some("ee".repeat(32)),
        ..Config::default()
    };
    for response in ["", "n", "no", "maybe"] {
        let err = prompt::resolve(
            &args,
            &config,
            &mut answers(&[(&nsec(), true), (response, false)]),
        )
        .await
        .unwrap_err();
        assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    }
    let known = from_secret(&hex_key()).await.unwrap();
    for response in ["Y", " yes\n"] {
        let input = prompt::resolve(
            &args,
            &config,
            &mut answers(&[(&nsec(), true), (response, false)]),
        )
        .await
        .unwrap();
        assert!(input.as_ref().unwrap().1.is_some());
        let signed = signer_from_input(input, &config).await.unwrap();
        assert_eq!(signed.pubkey(), known.pubkey());
    }

    let matching = Config {
        bunker_pubkey: Some(known.pubkey().into()),
        ..Config::default()
    };
    let (_, checked) = prompt::resolve(&args, &matching, &mut answers(&[(&nsec(), true)]))
        .await
        .unwrap()
        .unwrap();
    assert!(checked.is_some());

    // A failed derivation is best-effort while prompting. The actual signer
    // acquisition will return the error if this command needs one.
    let (_, checked) = prompt::resolve(&args, &matching, &mut answers(&[("nsec1invalid", true)]))
        .await
        .unwrap()
        .unwrap();
    assert!(checked.is_none());
}

#[test]
fn bunker_urls_decode_repeated_relays_and_special_characters_without_echoing_bearer_tokens() {
    let key = "1234567890abcdef".repeat(4);
    let url = format!(
        "bunker://{key}?relay=wss%3A%2F%2Fone.test%3Ftoken%3Dabc&relay=ws://two.test&secret=secret%20with%20spaces"
    );
    let parsed = parse_bunker_url(&url).unwrap();
    assert_eq!(parsed.remote, key);
    assert_eq!(parsed.relays, ["wss://one.test?token=abc", "ws://two.test"]);
    assert_eq!(parsed.bunker_secret.as_deref(), Some("secret with spaces"));
    assert!(!format!("{parsed:?}").contains("secret with spaces"));

    for (bad, expected) in [
        (
            "https://example.test".to_owned(),
            "Invalid bunker URL format",
        ),
        (format!("bunker://{key}"), "missing relays"),
        ("bunker://[?relay=ws://test".to_owned(), "invalid URL"),
        (
            format!("bunker://{key}?relay=https://test&secret=private-token"),
            "Failed to parse",
        ),
        (
            "bunker://bad?relay=wss://example.test".to_owned(),
            "Failed to parse",
        ),
    ] {
        let error = parse_bunker_url(&bad).unwrap_err();
        assert!(error.to_string().contains(expected));
        assert!(!format!("{error:?}").contains("private-token"));
    }
}

#[test]
fn nbunksec_roundtrips_an_applesauce_fixture_and_rejects_missing_or_corrupted_fields() {
    // Produced by the TypeScript Applesauce codec, including UTF-8 and ordered relay URLs.
    let fixture = "nbunksec1qqspzyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygpyq3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyqs3waehxw309ahkuefwv4uxzmtsd3jsyxthwvaz7tm5wahjuetcv9khqmr99acxzarg8aur6vcrqa3kesafyq3nz958d5n";
    let mut data = BunkerInfo {
        pubkey: "11".repeat(32),
        local_key: "22".repeat(32),
        relays: vec![
            "wss://one.example".into(),
            "ws://two.example/path?x=3".into(),
        ],
        secret: Some("clé #1".into()),
    };
    assert_eq!(encode_nbunksec(&data).unwrap(), fixture);
    assert_eq!(decode_nbunksec(fixture).unwrap(), data);
    data.secret = None;
    assert_eq!(
        decode_nbunksec(&encode_nbunksec(&data).unwrap()).unwrap(),
        data
    );
    assert!(
        decode_nbunksec("invalid")
            .unwrap_err()
            .to_string()
            .contains("Not a valid nbunksec")
    );
    assert!(decode_nbunksec(&fixture[..fixture.len() - 1]).is_err());
    data.relays.clear();
    let err = decode_nbunksec(&encode_nbunksec(&data).unwrap()).unwrap_err();
    assert!(err.to_string().contains("missing relays"));
    data.local_key = "private-token".into();
    let err = encode_nbunksec(&data).unwrap_err();
    assert!(!format!("{err:?}").contains("private-token"));
}

#[tokio::test]
async fn large_nip44_payloads_include_both_sides_of_the_extended_prefix_boundary() {
    let client = PrivateKeySigner::new();
    let remote = PrivateKeySigner::new();
    for size in [65_535, 65_536, 141_397] {
        let message = "a".repeat(size);
        let ciphertext = client
            .nip44_encrypt(&remote.public_key(), &message)
            .await
            .unwrap();
        let recovered = remote
            .nip44_decrypt(&client.public_key(), &ciphertext)
            .await
            .unwrap();
        assert_eq!(recovered.len(), size);
        assert_eq!(recovered, message);
    }
}

/// Interrupt, decline, then accept the same mismatch on a real, masked terminal.
#[tokio::test]
async fn interactive_confirmation_keeps_the_entered_key_private() -> Result<()> {
    use crate::test_pty::Pty;
    use portable_pty::{CommandBuilder, PtySize};
    use std::{
        env,
        time::{Duration, Instant},
    };

    const CHILD: &str = "NSYTE_AUTH_TERMINAL_CHILD";
    if env::var_os(CHILD).is_some() {
        #[cfg(windows)]
        crate::ui::init_ansi();
        let config = Config {
            bunker_pubkey: Some("ee".repeat(32)),
            ..Default::default()
        };
        // Interrupt once while typing the secret and once during confirmation.
        // Each attempt must release raw mode so the next prompt still works.
        for _ in 0..2 {
            let err = signer(&prompt_args(), &config).await.unwrap_err();
            assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 130);
            // Give each attempt its own row. ConPTY sends only changed cells.
            println!("\r");
        }
        let declined = signer(&prompt_args(), &config).await.unwrap_err();
        assert_eq!(declined.downcast_ref::<Exit>().unwrap().0, 1);
        let accepted = signer(&prompt_args(), &config).await?;
        assert_eq!(accepted.pubkey(), from_secret(&hex_key()).await?.pubkey());
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    let mut command = CommandBuilder::new(env::current_exe()?);
    command.args([
        "--exact",
        "auth::tests::interactive_confirmation_keeps_the_entered_key_private",
        "--nocapture",
    ]);
    command.cwd(dir.path());
    command.env(CHILD, "1");
    command.env("NO_COLOR", "1");
    command.env("TERM", "xterm-256color");
    command.env("NSYTE_TEST_MODE", "true");
    for key in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(key, dir.path());
    }
    let size = PtySize {
        rows: 40,
        cols: 132,
        ..Default::default()
    };
    let mut pty = Pty::spawn(command, size);
    let mut terminal = vt100::Parser::new(size.rows, size.cols, 0);
    let mut transcript = Vec::new();
    let mut consumed = None;
    let mut answers = [
        ("Enter your nsec or nbunksec:", "\x03".into()),
        ("Enter your nsec or nbunksec:", format!("{}\r", nsec())),
        ("Continue anyway?", "\x03".into()),
        ("Enter your nsec or nbunksec:", format!("{}\r", nsec())),
        ("Continue anyway?", "\r".into()),
        ("Enter your nsec or nbunksec:", format!("{}\r", nsec())),
        ("Continue anyway?", "yes\r".into()),
    ]
    .into_iter()
    .peekable();
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Ok(bytes) = pty.output.recv_timeout(Duration::from_millis(10)) {
            transcript.extend_from_slice(&bytes);
            terminal.process(&bytes);
            let screen = terminal.screen();
            let row = screen.cursor_position().0;
            let line = screen.rows(0, size.cols).nth(row.into()).unwrap();
            if let Some((_, answer)) =
                answers.next_if(|(text, _)| consumed != Some(row) && line.contains(text))
            {
                consumed = Some(row);
                pty.send(answer.as_bytes());
            }
        }
        if let Some(status) = pty.child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            bail!(
                "Timed out waiting for the account confirmation prompt ({} answers left)",
                answers.len()
            );
        }
    };
    assert!(status.success());
    assert_eq!(answers.len(), 0);
    let screen = terminal.screen().contents();
    assert!(screen.contains(&"*".repeat(nsec().len())));
    assert!(!screen.contains(&nsec()));
    assert!(!String::from_utf8_lossy(&transcript).contains(&nsec()));
    Ok(())
}

#[test]
fn broken_prompt_streams_report_errors_without_echoing_input() {
    use std::io::{BufWriter, Cursor};
    let mut input = Cursor::new(b"private-input\n");
    let mut closed = [0u8; 0];
    assert!(prompt::read_pipe("prompt", &mut input, &mut closed.as_mut_slice()).is_err());
    let mut buffered = BufWriter::new(closed.as_mut_slice());
    assert!(prompt::read_pipe("prompt", &mut input, &mut buffered).is_err());
    assert_eq!(input.position(), 0);
    let mut output = Vec::new();
    assert!(prompt::read_pipe("prompt", &mut Cursor::new([0xff]), &mut output).is_err());
    assert_eq!(
        prompt::read_pipe("prompt", &mut input, &mut output).unwrap(),
        "private-input\n"
    );
    assert_eq!(output, b"prompt prompt ");
}
