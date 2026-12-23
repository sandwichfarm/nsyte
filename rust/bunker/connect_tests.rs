use super::*;
use crate::{
    bunker::tests::{REMOTE, Reply, Script, USER, saved, write_project},
    config,
};
use tempfile::tempdir;

async fn no_storage(_: bool) -> Result<Store> {
    anyhow::bail!("storage unavailable")
}

async fn session(source: Source) -> Result<Pairing> {
    let account = match source {
        Source::Url(_) => REMOTE,
        Source::Qr(_) => USER,
    }
    .to_owned();
    Ok(Pairing {
        account,
        value: Zeroizing::new(saved()),
        signer: auth::from_secret(&"44".repeat(32)).await?,
    })
}

#[test]
fn command_options_encode_multiple_relays_and_special_characters() -> Result<()> {
    let secret = "token & +?=#%";
    let args = Args::parse_from([
        "bunker",
        "connect",
        "--pubkey",
        REMOTE,
        "--relay",
        "relay.invalid, ws://127.0.0.1:8080, relay.invalid",
        "--secret",
        secret,
    ])?;
    let result = url_from_args(&args)?.unwrap();
    let url = url::Url::parse(&result)?;
    assert_eq!(url.host_str(), Some(REMOTE));
    let pairs = url.query_pairs().collect::<Vec<_>>();
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs[0].0, "relay");
    assert_eq!(pairs[0].1, "wss://relay.invalid/");
    assert_eq!(pairs[1].1, "ws://127.0.0.1:8080/");
    assert_eq!(pairs[2].0, "secret");
    assert_eq!(pairs[2].1, secret);
    assert!(url_from_args(&args.with("relay", "bad host")).is_err());
    assert!(
        !url_from_args(&args.with("secret", ""))?
            .unwrap()
            .contains("&secret=")
    );
    Ok(())
}

#[tokio::test]
async fn real_ci_connection_issues_single_session_without_project_or_keychain_access() -> Result<()>
{
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    auth::with_test_bunker(async |url| {
        let expected = auth::parse_bunker_url(&url)?;
        let args = Args::parse_from(["ci", &url])?;
        execute(&args, &project, &out, no_storage, pair).await?;
        let text = out.take();
        assert!(text.contains("Connecting to bunker for CI/CD use..."));
        assert!(text.contains("never stored to disk"));
        assert!(text.contains("Disconnected from bunker."));
        assert!(text.contains("Usage in CI/CD:"));
        assert!(text.ends_with("nsyte upload ./dist --sec ${NBUNK_SECRET}"));
        let sessions = text
            .lines()
            .filter(|s| s.starts_with("nbunksec1"))
            .collect::<Vec<_>>();
        assert_eq!(sessions.len(), 1);
        let info = auth::decode_nbunksec(sessions[0])?;
        assert_eq!(info.pubkey, expected.remote);
        assert!(info.secret.is_none());
        assert_eq!(info.relays, expected.relays);
        assert!(dir.path().read_dir()?.next().is_none());
        Ok::<(), anyhow::Error>(())
    })
    .await
}

#[tokio::test]
async fn ci_and_no_persist_stay_ephemeral_after_incomplete_input_and_retry() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    write_project(&project, Some(USER))?;
    for args in [
        Args::parse_from(["bunker", "connect", "bunker://incomplete", "--no-persist"])?,
        Args::parse_from(["ci", "bunker://incomplete"])?,
    ] {
        let out = Script::with([
            Reply::Confirm(true),
            Reply::Select(1),
            Reply::Text("bad".into()),
            Reply::Text(format!("bunker://{REMOTE}?relay=wss://relay.invalid")),
        ]);
        execute(&args, &project, &out, no_storage, session).await?;
        let text = out.take();
        assert!(text.contains("Shell metacharacters"));
        assert!(text.contains("Bunker URL must start"));
        assert!(text.contains("Successfully connected to bunker 22222222..."));
        assert!(text.contains("will NOT be stored"));
        assert!(text.ends_with("Disconnected from bunker.") || args.command == "ci");
        assert_eq!(text.matches(&saved()).count(), 1);
        assert_eq!(
            config::read(&project)?.unwrap().bunker_pubkey.as_deref(),
            Some(USER)
        );
    }
    Ok(())
}

#[tokio::test]
async fn qr_flow_reprompts_and_persists_under_user_identity() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    write_project(&project, None)?;
    let args = Args::parse_from(["bunker", "connect", "--force-encrypted-storage"])?;
    let out = Script::with([
        Reply::Select(0),
        Reply::Text("bad host".into()),
        Reply::Text("relay.invalid,relay.invalid".into()),
        Reply::Confirm(true),
    ]);
    let store = Store::isolated(&dir.path().join("vault"), None)?;
    let open = async |force: bool| {
        assert!(force);
        Ok(store.clone())
    };
    execute(&args, &project, &out, open, session).await?;
    let text = out.take();
    assert!(text.contains("Invalid relay URL"));
    assert!(text.contains("Initiating Nostr Connect as 'nsyte' on relays: wss://relay.invalid/"));
    assert!(text.contains("Successfully connected to bunker 11111111..."));
    assert!(text.contains("Generated and stored nbunksec string."));
    assert!(!text.contains(&saved()));
    assert_eq!(*store.get(USER).await?.unwrap(), saved());
    assert_eq!(
        config::read(&project)?.unwrap().bunker_pubkey.as_deref(),
        Some(USER)
    );
    // The file-backend preference cannot override explicit no-persist.
    store.delete(USER).await?;
    out.append(Reply::Select(0));
    out.append(Reply::Text(String::new()));
    execute(
        &args.with("no-persist", "true"),
        &project,
        &out,
        open,
        session,
    )
    .await?;
    assert!(out.take().contains("will NOT be stored"));
    assert!(store.accounts().await?.is_empty());
    Ok(())
}

#[test]
fn empty_or_separator_only_qr_input_uses_default_relay() -> Result<()> {
    for input in ["", DEFAULT_RELAY, ", , "] {
        let out = Script::with([Reply::Text(input.into())]);
        assert!(matches!(qr_relays(&out)?, Source::Qr(relays) if relays == [DEFAULT_RELAY]));
        assert_eq!(out.take().contains("No relays provided"), input == ", , ");
    }
    Ok(())
}

#[tokio::test]
async fn diagnostic_exit_behavior_matches_cliffy_and_disconnects_on_storage_failure() -> Result<()>
{
    let dir = tempdir()?;
    let path = dir.path().join("config.json");
    let out = Script::default();
    // The Deno handler reports pairing errors in its own output, leaving the
    // process status at success and still showing CI usage.
    for (bad, expected, quote_hint) in [
        (
            "invalid://url?relay=redacted",
            "Invalid bunker URL format",
            true,
        ),
        (
            "bunker://[?name=test&relay=wss://relay.invalid",
            "Failed to parse bunker URL: invalid URL",
            true,
        ),
        (
            "bunker://host?name=test&secret=one-use-token",
            "Failed to parse bunker URL: missing relays",
            false,
        ),
    ] {
        execute(
            &Args::parse_from(["ci", bad])?,
            &path,
            &out,
            no_storage,
            pair,
        )
        .await?;
        let text = out.take();
        assert!(text.contains(&format!("Failed to connect to bunker: {expected}")));
        assert!(!text.contains(bad));
        assert!(!text.contains("one-use-token"));
        assert_eq!(text.contains("Remember to properly quote URLs"), quote_hint);
        assert!(text.contains("Usage in CI/CD:"));
    }
    out.append(Reply::Confirm(false));
    execute(
        &Args::parse_from(["bunker", "connect", "bad"])?,
        &path,
        &out,
        no_storage,
        pair,
    )
    .await?;
    assert!(!out.take().contains("Connecting to bunker via URL"));
    out.append(Reply::Cancel);
    let cancel = execute(&Args::parse_from(["ci"])?, &path, &out, no_storage, pair)
        .await
        .unwrap_err();
    assert_eq!(cancel.downcast_ref::<crate::Exit>().unwrap().0, 130);
    auth::with_test_bunker(async |url| {
        let args = Args::parse_from(["bunker", "connect", &url])?;
        execute(&args, &path, &out, no_storage, pair).await
    })
    .await?;
    let text = out.take();
    assert!(text.contains("Failed to connect to bunker: storage unavailable"));
    assert!(text.contains("Disconnected from bunker."));
    assert!(!text.contains("Successfully connected"));
    assert!(!text.contains("nbunksec1"));
    assert!(!text.contains("Remember to properly quote URLs"));
    Ok(())
}

#[tokio::test]
async fn pairing_distinguishes_qr_user_identity_from_url_service_identity() -> Result<()> {
    for qr in [false, true] {
        auth::with_test_bunker(async |url| {
            let expected = auth::parse_bunker_url(&url)?;
            let source = if qr {
                Source::Qr(expected.relays.clone())
            } else {
                Source::Url(Zeroizing::new(url.clone()))
            };
            // Simulate the QR scan with a loopback NIP-46 signer whose author
            // and service use different keys.
            let initiate = async |app: &str, relays: &[String]| {
                assert_eq!(app, "nsyte");
                assert_eq!(relays, expected.relays);
                auth::from_secret(&url).await
            };
            // Pasting an existing token must never trigger the signer's import path.
            let token = Source::Url(Zeroizing::new(saved()));
            let error = pair_with(token, initiate).await.err().unwrap();
            assert!(error.to_string().contains("Invalid bunker URL format"));
            let result = pair_with(source, initiate).await?;
            assert_ne!(result.signer.pubkey(), expected.remote);
            assert_eq!(
                result.account,
                if qr {
                    result.signer.pubkey()
                } else {
                    &expected.remote
                }
            );
            assert_eq!(
                auth::decode_nbunksec(&result.value)?.pubkey,
                expected.remote
            );
            Ok::<(), anyhow::Error>(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn interrupt_during_retry_finishes_with_interrupt_exit_code() -> Result<()> {
    let dir = tempdir()?;
    let out = Script::with([Reply::Cancel]);
    let args = Args::parse_from(["ci", "bunker://incomplete"])?;
    let result = execute(&args, dir.path(), &out, no_storage, pair)
        .await
        .unwrap_err();
    assert_eq!(result.downcast_ref::<crate::Exit>().unwrap().0, 130);
    assert!(!out.take().contains("Usage in CI/CD"));
    Ok(())
}
