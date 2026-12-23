use super::*;
use std::fs;
use tempfile::tempdir;

fn configured() -> Config {
    Config {
        relays: vec!["ws://127.0.0.1:1/".into()],
        servers: vec!["http://127.0.0.1:1".into()],
        id: Some("saved".into()),
        ..Config::default()
    }
}

fn local_key() -> String {
    nostr::Keys::generate().secret_key().to_secret_hex()
}

#[tokio::test]
async fn setup_applies_to_missing_projects_and_existing_projects_without_a_key() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("custom.json");
    let args = Args::default()
        .with("config", path.to_str().unwrap())
        .with("name", "override");
    let key = local_key();
    let public = auth::from_secret(&key).await.unwrap();
    for (existing, cli_key, gateways) in [
        (false, false, vec![]),
        (true, false, vec![]),
        (true, false, vec!["sites.example.org".to_owned()]),
        (true, true, vec![]),
    ] {
        let mut config = configured();
        config.gateway_hostnames = gateways.clone();
        let args = if cli_key {
            args.with("sec", &key)
                .with("no-config", "true")
                .with("relays", &config.relays[0])
                .with("servers", &config.servers[0])
        } else {
            args.clone()
        };
        if existing {
            fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();
        }
        let mut project = Project::load_with(&args, async |input| {
            assert!(!cli_key, "a complete CLI invocation must not prompt");
            assert_eq!(config::path(input), path);
            Ok((config, Some(key.clone())))
        })
        .await
        .unwrap();
        assert_eq!(project.config.id.as_deref(), Some("override"));
        if gateways.is_empty() {
            assert_eq!(project.config.gateway_hostnames, ["nsite.lol"]);
        } else {
            assert_eq!(project.config.gateway_hostnames, gateways);
        }
        assert_eq!(
            project.signer(&args).await.unwrap().pubkey(),
            public.pubkey()
        );
    }

    let mut invalid = configured();
    invalid.id = Some("Bad_ID".into());
    let mut project = Project {
        config: invalid,
        credentials: None,
    };
    let error = project.apply(&Args::default()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Update .nsite/config.json: \"id\": \"bad-id\"")
    );
    assert!(
        project
            .signer(&args)
            .await
            .unwrap_err()
            .to_string()
            .contains("No valid signing method")
    );
}

#[tokio::test]
async fn interactive_target_overrides_preserve_the_other_configured_endpoints() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("site.json");
    let saved = configured();
    fs::write(&path, serde_json::to_string(&saved).unwrap()).unwrap();
    let args = Args::default()
        .with("config", path.to_str().unwrap())
        .with("sec", local_key());
    let server = "http://127.0.0.1:3101";
    let relay = "ws://127.0.0.1:3201/";
    let overridden = Project::load(&args.with("servers", server)).await.unwrap();
    assert_eq!(overridden.config.servers, [server]);
    assert_eq!(overridden.config.relays, saved.relays);
    let overridden = Project::load(&args.with("relays", relay)).await.unwrap();
    assert_eq!(overridden.config.relays, [relay]);
    assert_eq!(overridden.config.servers, saved.servers);
    assert_eq!(config::read(&path).unwrap().unwrap(), saved);
}

/// A short-lived substitute for the credential store with no system keychain access.
#[derive(Default)]
struct Credentials {
    stored: Option<String>,
    pairing: Option<Signer>,
    decline_identity: bool,
    storage_unavailable: bool,
    confirms: usize,
    saves: usize,
}

impl Credentials {
    async fn sign_in(&mut self, project: &mut Project, args: &Args) -> Result<Signer> {
        let pairing = self.pairing.as_ref();
        project
            .signer_with(
                args,
                async |_| Ok(self.stored.clone()),
                async { pairing.cloned().context("no pairing available") },
                |_, default| {
                    assert!(!default, "switching accounts must require confirmation");
                    self.confirms += 1;
                    Ok(!self.decline_identity)
                },
                async |account, token| {
                    let signer = pairing.unwrap();
                    assert_eq!(account, signer.pubkey());
                    assert_eq!(
                        auth::decode_nbunksec(token)?.pubkey,
                        signer.remote().unwrap()
                    );
                    ensure!(!self.storage_unavailable, "store unavailable");
                    self.saves += 1;
                    Ok(())
                },
            )
            .await
    }
}

#[tokio::test]
async fn missing_or_broken_stored_credentials_have_actionable_guidance() {
    let key = local_key();
    let signer = auth::from_secret(&key).await.unwrap();
    let mut credentials = Credentials::default();
    let mut project = Project {
        config: configured(),
        credentials: Some((Zeroizing::new("bad-key".into()), None)),
    };
    let args = Args::default().with("non-interactive", "true");
    assert!(credentials.sign_in(&mut project, &args).await.is_err());
    let missing = credentials.sign_in(&mut project, &args).await.unwrap_err();
    assert!(missing.to_string().contains("No valid signing method"));
    project.credentials = Some((Zeroizing::new(key.clone()), None));
    let provided = credentials.sign_in(&mut project, &args).await.unwrap();
    assert_eq!(provided.pubkey(), signer.pubkey());

    project.credentials = Some((Zeroizing::new("bad-key".into()), None));
    project.config.bunker_pubkey = Some(signer.pubkey().into());
    let error = credentials.sign_in(&mut project, &args).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cannot prompt for new bunker details")
    );
    credentials.stored = Some("invalid".into());
    for (args, hint) in [
        (args, "cannot re-prompt"),
        (Args::default(), "may be invalid"),
    ] {
        let error = credentials.sign_in(&mut project, &args).await.unwrap_err();
        assert!(error.to_string().contains(hint));
    }
    credentials.stored = None;
    let error = credentials
        .sign_in(&mut project, &Args::default())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "no pairing available");
    credentials.pairing = Some(signer.clone());
    assert!(
        credentials
            .sign_in(&mut project, &Args::default())
            .await
            .is_err(),
        "local keys cannot be saved as a bunker"
    );
    credentials.stored = Some(key);
    let restored = credentials
        .sign_in(&mut project, &Args::default())
        .await
        .unwrap();
    assert_eq!(restored.pubkey(), signer.pubkey());
    assert_eq!(credentials.saves, 0);
}

/// Respond to the same three-option prompt for QR, manual URL and cancellation.
async fn reconnect(choice: usize, input: &str, expected_relay: Option<&str>) -> Result<Signer> {
    let mut replies = ["ws://bad host", "wss://u:p@relay.test", input].into_iter();
    let mut urls = ["invalid", input].into_iter();
    let signer = pair(
        |_, choices| {
            assert_eq!(choices.len(), 3);
            Ok(choice)
        },
        |_, _| Ok(replies.next().unwrap().into()),
        |_| Ok(Zeroizing::new(urls.next().unwrap().into())),
        async |app, relays| {
            assert_eq!(app, "nsyte");
            assert_eq!(relays, [expected_relay.unwrap()]);
            auth::from_secret(&local_key()).await
        },
    )
    .await?;
    assert_eq!(replies.len(), if choice == 0 { 0 } else { 3 });
    assert_eq!(urls.len(), if choice == 1 { 0 } else { 2 });
    Ok(signer)
}

#[tokio::test]
async fn qr_reconnection_selects_default_or_validated_user_relays_and_supports_cancel() {
    for (chosen, expected) in [
        ("", "wss://relay.nsec.app"),
        ("ws://127.0.0.1:1234", "ws://127.0.0.1:1234/"),
    ] {
        let connected = reconnect(0, chosen, Some(expected)).await.unwrap();
        assert_eq!(connected.pubkey().len(), 64);
    }
    let aborted = reconnect(2, "", None).await.unwrap_err();
    assert!(aborted.to_string().contains("Failed to reconnect"));
}

#[tokio::test]
async fn one_time_bunker_pairing_confirms_identity_and_only_saves_the_public_key() {
    auth::with_test_bunker(async |url| {
        let signer = reconnect(1, &url, None).await.unwrap();
        let dir = tempdir().unwrap();
        let path = dir.path().join("project.json");
        let args = Args::default().with("config", path.to_str().unwrap());
        let mut saved = configured();
        saved.bunker_pubkey = Some("ab".repeat(32));
        fs::write(&path, serde_json::to_string(&saved).unwrap()).unwrap();
        let mut live = saved.clone();
        live.id = Some("cli-override".into());
        let mut credentials = Credentials {
            pairing: Some(signer.clone()),
            decline_identity: true,
            ..Default::default()
        };
        let mut project = Project {
            config: live,
            credentials: None,
        };
        let refused = credentials.sign_in(&mut project, &args).await.unwrap_err();
        assert!(refused.to_string().contains("Failed to reconnect"));
        assert_eq!(credentials.saves, 0);
        assert_eq!(project.config.bunker_pubkey, saved.bunker_pubkey);
        assert_eq!(config::read(&path).unwrap().unwrap(), saved);

        credentials.decline_identity = false;
        credentials.storage_unavailable = true;
        let failed = credentials.sign_in(&mut project, &args).await.unwrap_err();
        assert_eq!(failed.to_string(), "store unavailable");
        assert_eq!(credentials.saves, 0);
        assert_eq!(project.config.bunker_pubkey, saved.bunker_pubkey);
        assert_eq!(config::read(&path).unwrap().unwrap(), saved);

        credentials.storage_unavailable = false;
        let prior_prompts = credentials.confirms;
        for _ in 0..2 {
            let connected = credentials.sign_in(&mut project, &args).await.unwrap();
            assert_eq!(connected.pubkey(), signer.pubkey());
        }
        let live = project.config;
        assert_eq!(credentials.saves, 2);
        assert_eq!(
            credentials.confirms,
            prior_prompts + 1,
            "reconnection with the same key should not re-prompt"
        );
        saved.bunker_pubkey = Some(signer.pubkey().into());
        assert_eq!(config::read(&path).unwrap().unwrap(), saved);
        assert_eq!(live.id.as_deref(), Some("cli-override"));
        assert!(!fs::read_to_string(path).unwrap().contains("nbunksec"));
        let mut project = Project {
            config: live,
            credentials: Some((Zeroizing::new(url), Some(signer.clone()))),
        };
        assert_eq!(
            project.signer(&args).await.unwrap().pubkey(),
            signer.pubkey()
        );
    })
    .await;
}
