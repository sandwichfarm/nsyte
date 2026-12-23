use super::*;
use anyhow::Context;
use serde_json::json;
use std::{cell::RefCell, collections::VecDeque, fs};
use tempfile::tempdir;

#[derive(Default)]
struct Script {
    selections: VecDeque<usize>,
    responses: VecDeque<&'static str>,
    confirm: bool,
    generated: bool,
    accounts: Vec<String>,
    paired: RefCell<Option<Connection>>,
    offline: bool,
}

impl Script {
    fn new(choices: &[usize], answers: &[&'static str]) -> Self {
        Self {
            selections: choices.iter().copied().collect(),
            responses: answers.iter().copied().collect(),
            ..Self::default()
        }
    }

    fn finished(&self) {
        assert!(self.selections.is_empty());
        assert!(self.responses.is_empty());
    }
}

impl Setup for Script {
    fn select(&mut self, message: &str, choices: &[&str]) -> Result<usize> {
        let choice = self.selections.pop_front().context("missing selection")?;
        assert!(choice < choices.len(), "{message}");
        Ok(choice)
    }
    fn input(&mut self, message: &str, suggestions: &[&str]) -> Result<String> {
        if message == "Enter relay URL:" {
            assert_eq!(suggestions, RELAYS);
        }
        if message == "Enter blossom server URL:" {
            assert_eq!(suggestions, SERVERS);
        }
        Ok(self
            .responses
            .pop_front()
            .context("missing answer")?
            .to_owned())
    }
    fn secret(&mut self, message: &str) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(self.input(message, &[])?))
    }
    fn confirm(&mut self, message: &str, default: bool) -> Result<bool> {
        assert!(message.contains("reinitialize"));
        assert!(!default);
        Ok(self.confirm)
    }
    fn show_key(&mut self, key: &str) -> Result<()> {
        assert!(nostr::SecretKey::parse(key).is_ok());
        assert!(!self.generated);
        self.generated = true;
        Ok(())
    }
    async fn bunkers(&self) -> Result<Vec<String>> {
        Ok(self.accounts.clone())
    }
    async fn connect(&self, connection: Connection) -> Result<String> {
        ensure!(!self.offline, "disconnected");
        self.paired.replace(Some(connection));
        Ok("ab".repeat(32))
    }
}

#[tokio::test]
async fn new_named_site_recovers_from_invalid_input_and_never_stores_the_secret() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let mut ui = Script::new(
        &[1, 1],
        &[
            "private-input",
            "",
            "Blog",
            " blog ",
            "My blog",
            "Words",
            "not a url",
            "user:password@relay.example.org",
            "relay.example.org",
            "",
            "missing-protocol",
            "https://cdn.example.org/?token=demo",
            "https://cdn.example.org",
            "",
        ],
    );
    let (cfg, secret) = configure(&mut ui, &file, None, false).await?;
    ui.finished();
    assert_eq!(secret.unwrap().as_str(), "private-input");
    assert_eq!(cfg.id.as_deref(), Some("blog"));
    assert_eq!(cfg.title.as_deref(), Some("My blog"));
    assert_eq!(cfg.description.as_deref(), Some("Words"));
    assert_eq!(cfg.relays, ["wss://relay.example.org/"]);
    assert_eq!(cfg.servers, ["https://cdn.example.org"]);
    assert!(!fs::read_to_string(&file)?.contains("private-input"));
    assert_eq!(read(&file)?, Some(cfg));
    Ok(())
}

#[tokio::test]
async fn generated_key_root_configuration_and_order() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let mut ui = Script::new(&[0, 0], &["Title", "", "", ""]);
    let (_, credential) = configure(&mut ui, &file, None, false).await?;
    ui.finished();
    assert!(ui.generated);
    let source = fs::read_to_string(&file)?;
    assert!(!source.contains(credential.unwrap().as_str()));
    assert_eq!(
        source,
        serde_json::to_string_pretty(&json!({
            "$schema":SCHEMA["$id"], "relays":[], "servers":[], "id":null,"title":"Title"
        }))?
    );
    Ok(())
}

#[tokio::test]
async fn existing_site_prompts_only_for_missing_identity() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let cfg = Config {
        title: Some("Keep this".into()),
        ..Config::default()
    };
    save(&file, &cfg)?;
    let before = fs::read(&file)?;
    let mut ui = Script::new(&[1], &["ephemeral"]);
    let (_, secret) = configure(&mut ui, &file, read(&file)?, false).await?;
    ui.finished();
    assert!(secret.is_some());
    assert_eq!(fs::read(&file)?, before);
    assert!(!file.with_extension("json.backup").exists());
    let mut ui = Script::new(&[2, 1], &[]);
    ui.accounts = vec!["aa".repeat(32), "bb".repeat(32)];
    let (updated, secret) = configure(&mut ui, &file, read(&file)?, false).await?;
    ui.finished();
    assert_eq!(updated.bunker_pubkey, Some("bb".repeat(32)));
    assert_eq!(updated.title, cfg.title);
    assert!(secret.is_none());
    assert_eq!(fs::read(file.with_extension("json.backup"))?, before);
    assert_eq!(read(&file)?, Some(updated));
    initialize(&mut ui, &file).await?;
    ui.finished();
    Ok(())
}

#[tokio::test]
async fn new_bunker_qr_and_uri_sessions_persist_only_the_account() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    for answer in ["", ", ,", "relay.example.org"] {
        let mut ui = Script::new(&[2, 0, 0], &["not a host", answer, "", "", "", ""]);
        let (cfg, secret) = configure(&mut ui, &file, None, false).await?;
        ui.finished();
        let Some(Connection::Qr(relays)) = ui.paired.into_inner() else {
            panic!("expected QR request")
        };
        assert_eq!(
            relays,
            [if answer.contains("relay") {
                "wss://relay.example.org/"
            } else {
                CONNECT_RELAY
            }]
        );
        assert_eq!(cfg.bunker_pubkey, Some("ab".repeat(32)));
        assert_eq!(Some(cfg), read(&file)?);
        assert!(secret.is_none());
    }
    let mut ui = Script::new(&[3, 1], &["wrong", "bunker://pair?secret=invitation"]);
    ui.accounts.push("cd".repeat(32));
    configure(&mut ui, &file, Some(Config::default()), false).await?;
    let Some(Connection::Uri(uri)) = ui.paired.into_inner() else {
        panic!("expected URI request")
    };
    assert!(uri.starts_with("bunker://"));
    assert!(!fs::read_to_string(&file)?.contains("invitation"));
    let mut ui = Script::new(&[2, 1], &["bunker://test"]);
    ui.offline = true;
    let err = configure(&mut ui, &file, None, false).await.unwrap_err();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    Ok(())
}

#[tokio::test]
async fn loopback_pairing_hands_the_reusable_session_to_storage() -> Result<()> {
    auth::with_test_bunker(async |uri| {
        let key = pair(
            Connection::Uri(Zeroizing::new(uri)),
            async |pubkey, session| {
                assert_eq!(pubkey.len(), 64);
                let record = auth::decode_nbunksec(session)?;
                assert!(record.secret.is_none());
                assert!(
                    record
                        .relays
                        .iter()
                        .all(|url| url.starts_with("ws://127.0.0.1:"))
                );
                Ok(())
            },
        )
        .await?;
        assert_eq!(key.len(), 64);
        Ok::<(), anyhow::Error>(())
    })
    .await?;
    assert!(
        Terminal
            .connect(Connection::Uri(Zeroizing::new("bunker://bad".into())))
            .await
            .is_err()
    );
    assert!(
        Terminal
            .connect(Connection::Qr(vec!["invalid".into()]))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn reinitialize_only_replaces_the_specified_file_when_complete() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("custom.json");
    fs::write(&file, "{")?;
    let mut ui = Script::default();
    let err = initialize(&mut ui, &file).await.unwrap_err();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    assert_eq!(fs::read_to_string(&file)?, "{");
    ui.confirm = true;
    assert!(initialize(&mut ui, &file).await.is_err());
    assert_eq!(fs::read_to_string(&file)?, "{");
    let mut ui = Script::new(&[1, 0], &["key", "", "", "", ""]);
    ui.confirm = true;
    initialize(&mut ui, &file).await?;
    ui.finished();
    assert!(read(&file)?.is_some());
    assert_eq!(fs::read_to_string(file.with_extension("json.backup"))?, "{");
    assert!(initialize(&mut ui, dir.path()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn setup_noninteractive_and_already_initialized_paths() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let args = Args::parse_from(["init", "--config", file.to_str().unwrap()])?;
    let skip = args.with("non-interactive", "true");
    assert_eq!(setup(&skip).await?, Config::default());
    assert!(!file.exists());
    save(&file, &Config::default())?;
    assert!(setup_with_secret(&skip).await.is_err());
    let cfg = Config {
        bunker_pubkey: Some("00".repeat(32)),
        ..Config::default()
    };
    save(&file, &cfg)?;
    assert_eq!(setup(&skip).await?, cfg);
    assert_eq!(setup_with_secret(&args).await?, (cfg, None));
    crate::config::run(&args).await?;
    assert!(
        init(&args.with("config", dir.path().to_string_lossy()))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn cancelled_connect_and_site_prompts_preserve_the_project() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("site.json");
    for selections in [&[2][..], &[2, 0], &[1], &[1, 1]] {
        let answers = if selections[0] == 1 {
            &["unused"][..]
        } else {
            &[][..]
        };
        let mut ui = Script::new(selections, answers);
        assert!(configure(&mut ui, &file, None, false).await.is_err());
        assert!(!file.exists());
    }
    Ok(())
}

#[tokio::test]
async fn unattended_setup_refuses_to_prompt_or_print_key_material() {
    use std::io::IsTerminal;
    if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        assert!(choose_key().await.is_err());
        assert!(Terminal.show_key("sensitive").is_err());
        let err = crate::config::run(&Args::parse_from(["config"]).unwrap())
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("Config editor requires an interactive terminal")
        );
    }
}

#[tokio::test]
async fn noninteractive_setup_skips_all_prompts_and_does_not_create_files() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let mut ui = Script::default();
    let (fresh, key) = configure(&mut ui, &file, None, true).await?;
    assert_eq!(fresh, Config::default());
    assert!(key.is_none());
    let err = configure(&mut ui, &file, Some(fresh.clone()), true)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("No key configuration"));
    let project = Config {
        bunker_pubkey: Some("12".repeat(32)),
        ..fresh
    };
    assert_eq!(
        configure(&mut ui, &file, Some(project.clone()), true).await?,
        (project, None)
    );
    assert!(!file.exists());
    assert!(!ui.generated);
    assert!(ui.paired.borrow().is_none());
    Ok(())
}

#[tokio::test]
async fn initialization_errors_preserve_the_underlying_exit_and_existing_file() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let mut missing_choice = Script::default();
    let err = initialize(&mut missing_choice, &file).await.unwrap_err();
    assert_eq!(err.to_string(), "missing selection");
    assert!(!file.exists());

    fs::write(&file, "{")?;
    let mut offline = Script::new(&[2, 1], &["bunker://unavailable"]);
    offline.confirm = true;
    offline.offline = true;
    let err = initialize(&mut offline, &file).await.unwrap_err();
    offline.finished();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    assert_eq!(fs::read_to_string(&file)?, "{");
    assert!(!file.with_extension("json.backup").exists());
    Ok(())
}
