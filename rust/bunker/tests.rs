use super::*;
use crate::{Config, ui::strip_ansi};
use rustic_applesauce::helpers::{ProfilePointer, nprofile_encode};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use tempfile::tempdir;

pub(super) const USER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
pub(super) const REMOTE: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const OTHER: &str = "3333333333333333333333333333333333333333333333333333333333333333";

pub(super) fn saved() -> String {
    auth::encode_nbunksec(&auth::BunkerInfo {
        pubkey: REMOTE.into(),
        local_key: "44".repeat(32),
        secret: None,
        relays: vec!["wss://relay.invalid".into(), "wss://other.invalid".into()],
    })
    .unwrap()
}

pub(super) fn write_project(path: &Path, account: Option<&str>) -> Result<()> {
    config::save(
        path,
        &Config {
            relays: vec!["wss://relay.invalid".into()],
            servers: vec!["https://blossom.invalid".into()],
            bunker_pubkey: account.map(String::from),
            ..Default::default()
        },
    )
}

pub(super) enum Reply {
    Select(usize),
    Confirm(bool),
    Text(String),
    Cancel,
}

#[derive(Default)]
pub(super) struct Script {
    replies: RefCell<VecDeque<Reply>>,
    output: RefCell<Vec<String>>,
}

impl Script {
    pub fn with(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: RefCell::new(replies.into_iter().collect()),
            ..Default::default()
        }
    }
    pub fn append(&self, reply: Reply) {
        self.replies.borrow_mut().push_back(reply);
    }
    pub fn take(&self) -> String {
        self.output.take().join("\n")
    }
    fn next(&self, question: &str) -> Result<String> {
        self.line(question);
        match self
            .replies
            .borrow_mut()
            .pop_front()
            .expect("Unexpected prompt")
        {
            Reply::Cancel => Err(crate::Exit(130).into()),
            Reply::Confirm(yes) => Ok(yes.to_string()),
            Reply::Select(index) => Ok(index.to_string()),
            Reply::Text(text) => Ok(text),
        }
    }
}

impl Terminal for Script {
    fn line(&self, text: impl AsRef<str>) {
        self.output.borrow_mut().push(strip_ansi(text.as_ref()))
    }
    fn select(&self, question: &str, options: &[&str]) -> Result<usize> {
        assert!(!options.is_empty());
        let index = self.next(question)?.parse::<usize>()?;
        assert!(index < options.len());
        Ok(index)
    }
    fn confirm(&self, question: &str, default: bool) -> Result<bool> {
        assert_eq!(default, !question.starts_with("Are you sure"));
        Ok(self.next(question)?.parse()?)
    }
    fn secret(&self, question: &str) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(self.input(question, &[])?))
    }
    fn input(&self, question: &str, _: &[&str]) -> Result<String> {
        self.next(question)
    }
}

fn commands<'a>(project: &'a Path, terminal: &'a Script) -> Result<Commands<'a, Script>> {
    Ok(Commands {
        store: Store::isolated(&project.parent().unwrap().join("store"), None)?,
        project,
        terminal,
    })
}

#[tokio::test]
async fn empty_store_and_invalid_imports() -> Result<()> {
    let dir = tempdir()?;
    let out = Script::default();
    let project = dir.path().join("config.json");
    let cmd = commands(&project, &out)?;
    for action in ["list", "export", "use", "remove"] {
        cmd.execute(&Args::parse_from(["bunker", action])?).await?;
        assert_eq!(out.take(), EMPTY);
    }
    let invalid = "a-credential-that-must-not-be-echoed";
    let args = Args::parse_from(["bunker", "import", invalid])?;
    let err = cmd.execute(&args).await.unwrap_err().to_string();
    assert!(err.starts_with("Failed to import nbunksec:"));
    assert!(!err.contains(invalid));
    out.append(Reply::Text(invalid.into()));
    out.append(Reply::Text(String::new()));
    cmd.import(None).await?;
    let text = out.take();
    assert!(text.contains("Invalid nbunksec string"));
    assert!(text.ends_with("Import cancelled."));
    assert!(cmd.store.accounts().await?.is_empty());
    assert!(cmd.execute(&Args::default()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn import_export_and_use_hide_private_material_except_for_explicit_export() -> Result<()> {
    let dir = tempdir()?;
    let value = saved();
    let out = Script::with([Reply::Text(format!("  {value}  ")), Reply::Confirm(true)]);
    let project = dir.path().join("config.json");
    let cmd = commands(&project, &out)?;
    cmd.execute(&Args::parse_from(["bunker", "import"])?)
        .await?;
    let text = out.take();
    assert!(text.contains("Successfully imported bunker with pubkey 22222222..."));
    assert!(text.contains("No project configuration found."));
    assert!(!text.contains(&value));
    assert!(!project.exists());
    assert_eq!(cmd.store.accounts().await?, [REMOTE]);
    out.append(Reply::Select(0));
    cmd.execute(&Args::parse_from(["bunker", "export"])?)
        .await?;
    let text = out.take();
    assert!(text.starts_with("Select a bunker to export:"));
    assert_eq!(text.matches(&value).count(), 1);
    assert!(text.ends_with(STORE_SECURELY));
    write_project(&project, None)?;
    out.append(Reply::Select(0));
    cmd.execute(&Args::parse_from(["bunker", "use"])?).await?;
    assert!(
        out.take()
            .contains("Project configured to use bunker: npub1")
    );
    assert_eq!(
        config::read(&project)?.unwrap().bunker_pubkey.as_deref(),
        Some(REMOTE)
    );
    assert!(!fs::read_to_string(&project)?.contains(&value));
    out.append(Reply::Confirm(false));
    cmd.import(Some(&value)).await?;
    cmd.execute(&Args::parse_from(["bunker", "export", OTHER])?)
        .await?;
    assert!(
        out.take()
            .contains("No bunker found with pubkey 33333333...")
    );
    Ok(())
}

#[tokio::test]
async fn remote_signer_aliases_and_listing_preserve_account_identity() -> Result<()> {
    let dir = tempdir()?;
    let out = Script::default();
    let project = dir.path().join("config.json");
    let cmd = commands(&project, &out)?;
    cmd.store.put("bad-key", "corrupt").await?;
    cmd.store.put(USER, &saved()).await?;
    let profile = nprofile_encode(&ProfilePointer {
        pubkey: USER.into(),
        relays: vec!["wss://relay.invalid".into()],
    })
    .unwrap();
    for input in [
        USER.to_owned(),
        resolve::npub(USER)?,
        resolve::npub(REMOTE)?,
        profile,
    ] {
        assert_eq!(cmd.resolve_account(&input).await?, USER);
    }
    assert_eq!(cmd.resolve_account(OTHER).await?, OTHER);
    assert!(cmd.resolve_account("invalid").await.is_err());
    cmd.list().await?;
    let text = out.take();
    assert!(text.contains("Stored Bunkers:"));
    assert!(text.contains("bad-key... (Corrupted or invalid nbunksec)"));
    assert!(text.contains("Pubkey: 1111111111111111...11111111"));
    assert!(text.contains("Relays: wss://relay.invalid, wss://other.invalid"));
    assert!(text.contains("Current project is not configured"));
    assert!(!text.contains("nbunksec1"));
    write_project(&project, Some(USER))?;
    cmd.list().await?;
    assert!(out.take().contains("Current project uses bunker:\n- npub1"));
    write_project(&project, Some(OTHER))?;
    cmd.list().await?;
    assert!(out.take().contains(&format!("- {OTHER}")));
    fs::write(&project, "{")?;
    cmd.list().await?;
    assert!(out.take().contains("configuration could not be read"));
    cmd.store.put(REMOTE, &saved()).await?;
    assert_eq!(cmd.resolve_account(REMOTE).await?, REMOTE);
    Ok(())
}

#[tokio::test]
async fn removal_requires_confirmation_and_logout_is_best_effort() -> Result<()> {
    let dir = tempdir()?;
    let out = Script::with([Reply::Select(0), Reply::Confirm(false)]);
    let project = dir.path().join("config.json");
    let cmd = commands(&project, &out)?;
    write_project(&project, Some(USER))?;
    cmd.store.put(USER, &saved()).await?;
    cmd.execute(&Args::parse_from(["bunker", "remove"])?)
        .await?;
    assert!(out.take().contains("Operation cancelled."));
    assert_eq!(cmd.store.accounts().await?, [USER]);
    let notified = Cell::new(false);
    let logout = async |value: &str| {
        assert_eq!(value, saved());
        notified.set(true);
        false
    };
    out.append(Reply::Confirm(false));
    cmd.remove(USER, logout).await?;
    assert!(!notified.get());
    for clear in [false, true] {
        notified.set(false);
        out.append(Reply::Confirm(true));
        out.append(Reply::Confirm(clear));
        cmd.store.put(USER, &saved()).await?;
        cmd.remove(USER, logout).await?;
        assert!(notified.get());
        assert!(cmd.store.accounts().await?.is_empty());
        assert_eq!(
            config::read(&project)?.unwrap().bunker_pubkey.is_none(),
            clear
        );
        let text = out.take();
        assert!(text.contains("Notifying bunker"));
        assert!(text.contains("removed from system storage."));
        assert_eq!(text.contains("Bunker removed from project"), clear);
    }
    out.append(Reply::Confirm(true));
    notified.set(false);
    cmd.remove(OTHER, logout).await?;
    assert!(!notified.get());
    assert!(out.take().contains("No bunker found with pubkey"));
    // Removing a session outside a project, or from a project using another
    // account, must not offer to change the project configuration.
    write_project(&project, Some(OTHER))?;
    for in_project in [true, false] {
        if !in_project {
            fs::remove_file(&project)?;
        }
        let before = fs::read(&project).ok();
        notified.set(false);
        cmd.store.put(USER, &saved()).await?;
        out.append(Reply::Confirm(true));
        cmd.remove(USER, logout).await?;
        assert!(notified.get());
        assert!(cmd.store.get(USER).await?.is_none());
        assert_eq!(fs::read(&project).ok(), before);
        assert!(!out.take().contains("Remove it from project configuration?"));
    }
    write_project(&project, Some(USER))?;
    cmd.store.put(USER, &saved()).await?;
    out.append(Reply::Cancel);
    let err = cmd.remove(USER, logout).await.unwrap_err();
    assert_eq!(err.downcast_ref::<crate::Exit>().unwrap().0, 130);
    assert!(cmd.store.get(USER).await?.is_some());
    out.append(Reply::Confirm(true));
    out.append(Reply::Cancel);
    let err = cmd.remove(USER, logout).await.unwrap_err();
    assert_eq!(err.downcast_ref::<crate::Exit>().unwrap().0, 130);
    assert!(cmd.store.get(USER).await?.is_none());
    assert_eq!(
        config::read(&project)?.unwrap().bunker_pubkey.as_deref(),
        Some(USER)
    );
    Ok(())
}

#[tokio::test]
async fn migrate_discovers_only_project_bunker_and_keeps_encrypted_credentials() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    let cmd = commands(&project, &out)?;
    cmd.migrate(&[]).await?;
    assert!(out.take().contains("No nsyte bunkers found in keychain."));
    cmd.migrate(&[OTHER.into()]).await?;
    assert!(out.take().contains("No bunkers found in keychain."));
    assert!(cmd.migrate(&["invalid".into()]).await.is_err());
    write_project(&project, Some(USER))?;
    cmd.store.put(USER, &saved()).await?;
    cmd.execute(&Args::parse_from(["bunker", "migrate"])?)
        .await?;
    let text = out.take();
    assert!(text.contains("Testing 1 pubkey(s) from configs..."));
    assert!(text.contains("1 bunkers indexed"));
    assert_eq!(*cmd.store.get(USER).await?.unwrap(), saved());
    cmd.migrate(&[resolve::npub(USER)?, OTHER.into()]).await?;
    let text = out.take();
    assert!(text.contains("Migrating 2 specified pubkey(s)"));
    assert!(text.contains("1 pubkeys not found in keychain"));
    assert!(text.contains("✓ Indexed 11111111..."));
    assert_eq!(*cmd.store.get(USER).await?.unwrap(), saved());
    Ok(())
}

// The public API reads process-wide environment variables. Exercise it in an
// isolated child so parallel tests never change HOME or touch a real keychain.
#[tokio::test]
async fn public_api_in_a_private_home() -> Result<()> {
    use std::{env, process::Command};
    const CHILD: &str = "NSYTE_BUNKER_UNIT_CHILD";
    if let Some(home) = env::var_os(CHILD) {
        assert_eq!(env::var_os("HOME"), Some(home));
        assert_eq!(env::var("NSYTE_TEST_MODE")?, "true");
        // A visible prompt requires both streams to be terminals. Even a
        // default-yes question must decline when output is redirected.
        if io::stdin().is_terminal() {
            assert!(!io::stdout().is_terminal());
            assert!(!Console.confirm(USE_PROJECT, true)?);
            assert_eq!(list().await?, [REMOTE, USER]);
            return Ok(());
        }
        let value = saved();
        assert!(list().await?.is_empty());
        assert!(lookup(USER).await?.is_none());
        assert_eq!(store(&value).await?, REMOTE);
        store_as(USER, &value).await?;
        assert_eq!(lookup(USER).await?, Some(value.clone()));
        assert_eq!(list().await?, [REMOTE, USER]);
        assert!(store("invalid").await.is_err());
        assert!(store_as("invalid", &value).await.is_err());
        run(&Args::parse_from(["bunker", "list"])?).await?;
        run(&Args::parse_from(["bunker", "import", &value])?).await?;
        run(&Args::parse_from(["bunker", "remove", USER])?).await?;
        assert_eq!(list().await?, [REMOTE, USER]);
        run(&Args::parse_from(["ci", "invalid://host?relay=redacted"])?).await?;
        // A subprocess with piped stdio cannot fall back to a real prompt.
        assert!(Console.select("choose", &["one"]).is_err());
        assert!(Console.secret("secret").is_err());
        assert!(Console.input("input", &[]).is_err());
        assert!(confirm_on_terminal("confirm", true, true).is_err());
        return Ok(());
    }
    let dir = tempdir()?;
    let mut command = Command::new(env::current_exe()?);
    command
        .current_dir(dir.path())
        .args(["--exact", "bunker::tests::public_api_in_a_private_home"])
        .env("USER", "nsyte-test-user")
        .env("NSYTE_TEST_MODE", "true")
        .env("NSYTE_DISCOVERY_RELAYS", "")
        .env_remove("NSYTE_FORCE_ENCRYPTED_STORAGE")
        .env_remove("NSYTE_DISABLE_KEYCHAIN");
    for key in ["HOME", "USERPROFILE", "APPDATA", "XDG_CONFIG_HOME", CHILD] {
        command.env(key, dir.path());
    }
    let check = |command: &mut Command| -> Result<()> {
        let result = command.output()?;
        let output = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success(), "{output}");
        assert!(output.contains("1 passed"));
        Ok(())
    };
    check(&mut command)?;
    #[cfg(unix)]
    {
        let tty = portable_pty::native_pty_system().openpty(Default::default())?;
        let input = fs::File::open(tty.master.tty_name().unwrap())?;
        check(command.stdin(input))?;
    }
    Ok(())
}

#[tokio::test]
async fn interrupting_import_preserves_exit_code() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::with([Reply::Cancel]);
    let cmd = commands(&project, &out)?;
    let err = cmd
        .execute(&Args::parse_from(["bunker", "import"])?)
        .await
        .unwrap_err();
    assert_eq!(err.downcast_ref::<crate::Exit>().unwrap().0, 130);
    assert!(cmd.store.accounts().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn stale_and_inaccessible_index_entries_do_not_hide_working_accounts() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    let chain = Box::<storage::tests::MemoryChain>::default();
    let store = Store::isolated(dir.path(), Some(chain))?;
    store.index("missing").await?;
    store.index("locked").await?;
    store.put("legacy-name", &saved()).await?;
    store.put(USER, &saved()).await?;
    let cmd = Commands {
        store,
        project: &project,
        terminal: &out,
    };
    assert_eq!(cmd.resolve_account(OTHER).await?, OTHER);
    cmd.list().await?;
    let text = out.take();
    assert!(text.contains("locked... (Corrupted or invalid nbunksec)"));
    assert!(text.contains("- legacy-name...\n  Relays:"));
    assert_eq!(text.matches("Pubkey:").count(), 1);
    assert!(!text.contains("missing..."));
    assert!(text.contains("Relays: wss://relay.invalid"));
    Ok(())
}

#[tokio::test]
async fn migration_diagnostics_for_corrupt_files_and_unwritable_index_or_marker() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    let cmd = commands(&project, &out)?;
    let folder = dir.path().join("store");
    cmd.store.put(USER, &saved()).await?;
    let path = folder.join("secrets.enc");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    json["credentials"][format!("nsyte:{OTHER}")] = serde_json::Value::Null;
    fs::write(&path, serde_json::to_vec(&json)?)?;
    fs::create_dir(folder.join(".index-migration-done"))?;
    cmd.migrate(&[OTHER.into(), USER.into()]).await?;
    let text = out.take();
    assert!(text.contains("Error checking 33333333..."));
    assert!(text.contains("1 bunkers indexed"));
    let lock = folder.join("secrets.lock");
    fs::remove_file(&lock)?;
    fs::create_dir(lock)?;
    cmd.migrate(&[USER.into()]).await?;
    let text = out.take();
    assert!(text.contains("Error indexing 11111111..."));
    assert!(text.contains("0 bunkers indexed"));
    assert_eq!(*cmd.store.get(USER).await?.unwrap(), saved());
    Ok(())
}

#[tokio::test]
async fn relay_hints_and_malformed_records_are_safe_to_display() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    let cmd = commands(&project, &out)?;
    let mut info = auth::decode_nbunksec(&saved())?;
    info.relays.extend([
        "wss://host.invalid?token=private".to_owned(),
        "wss://user:private@host.invalid/".to_owned(),
        "wss://example.invalid/\x1b]0;title\x07".to_owned(),
    ]);
    cmd.store.put(USER, &auth::encode_nbunksec(&info)?).await?;
    cmd.list().await?;
    let text = out.take();
    assert!(text.contains("wss://relay.invalid"));
    assert!(text.contains("[redacted]"));
    assert!(!text.contains("private"));
    assert!(!text.contains(['\x1b', '\x07']));
    let path = dir.path().join("store/secrets.enc");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    data["credentials"][format!("nsyte:{USER}")] = serde_json::json!("untrusted credential data");
    fs::write(path, serde_json::to_vec(&data)?)?;
    let err = cmd.store.get(USER).await.unwrap_err();
    assert_eq!(err.to_string(), "Invalid encrypted credential");
    cmd.migrate(&[USER.into()]).await?;
    assert!(!out.take().contains("untrusted credential data"));
    Ok(())
}

#[tokio::test]
async fn migration_reads_only_the_account_from_legacy_project_files() -> Result<()> {
    let dir = tempdir()?;
    let project = dir.path().join("config.json");
    let out = Script::default();
    let cmd = commands(&project, &out)?;
    cmd.store.put(USER, &saved()).await?;
    let legacy = serde_json::json!({"bunkerPubkey":USER,"unknownLegacyOption":true}).to_string();
    fs::write(&project, &legacy)?;
    cmd.migrate(&[]).await?;
    assert!(out.take().contains("✓ Indexed 11111111..."));
    assert_eq!(fs::read_to_string(&project)?, legacy);
    write_project(&project, Some(OTHER))?;
    cmd.migrate(&[]).await?;
    let text = out.take();
    assert!(text.contains("Testing 1 pubkey(s) from configs..."));
    assert!(text.contains("No nsyte bunkers found in keychain."));
    assert!(!text.contains("✓ Indexed"));
    assert_eq!(cmd.store.accounts().await?, [USER]);
    for invalid in [
        "{",
        "{}",
        r#"{"bunkerPubkey":42}"#,
        r#"{"bunkerPubkey":"invalid@example.com"}"#,
    ] {
        fs::write(&project, invalid)?;
        cmd.migrate(&[]).await?;
        assert!(out.take().contains("No nsyte bunkers found in keychain."));
    }
    Ok(())
}
