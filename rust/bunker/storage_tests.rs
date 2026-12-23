use super::*;
use anyhow::bail;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tempfile::tempdir;

#[derive(Default)]
pub(in crate::bunker) struct MemoryChain(Mutex<BTreeMap<String, String>>);

impl Keychain for MemoryChain {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>> {
        if account == "locked" {
            bail!("locked")
        }
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(account)
            .cloned()
            .map(Zeroizing::new))
    }
    fn put(&self, account: &str, value: &str) -> Result<()> {
        if account == "unwritable" {
            bail!("read-only")
        }
        self.0.lock().unwrap().insert(account.into(), value.into());
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<bool> {
        Ok(self.0.lock().unwrap().remove(account).is_some())
    }
    fn accounts(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

#[test]
fn legacy_paths_and_system_identity() -> Result<()> {
    for (os, variable, standard, custom) in [
        (
            "linux",
            "XDG_CONFIG_HOME",
            "user/.config/nsite",
            "custom/nsite",
        ),
        (
            "windows",
            "APPDATA",
            "user/AppData/Roaming/nsite",
            "custom/nsite",
        ),
        (
            "macos",
            "IGNORED",
            "user/Library/Application Support/nsyte",
            "user/Library/Application Support/nsyte",
        ),
        (
            "unknown",
            "IGNORED",
            "user/.config/nsyte",
            "user/.config/nsyte",
        ),
    ] {
        let home = if os == "windows" {
            "USERPROFILE"
        } else {
            "HOME"
        };
        assert!(system_directory(os, |_| None).is_err());
        assert_eq!(
            system_directory(os, |key| (key == home).then(|| "user".into()))?,
            PathBuf::from(standard)
        );
        let paths = [(home, "user"), (variable, "custom")];
        let var = |key: &str| {
            paths
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, value)| PathBuf::from(value))
        };
        assert_eq!(system_directory(os, var)?, PathBuf::from(custom));
    }
    assert_eq!(
        machine_identity(Some("machine"), "macos", "aarch64", Some("alice")),
        "machine-darwin-aarch64-alice"
    );
    assert_eq!(
        machine_identity(Some("machine"), "linux", "x86_64", Some("bob")),
        "machine-linux-x86_64-bob"
    );
    assert_eq!(
        machine_identity(None, "windows", "x86_64", None),
        "fallback-host-windows-x86_64-default"
    );
    Ok(())
}

#[tokio::test]
async fn local_files_round_trip_and_concurrent_writes() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::isolated(dir.path(), None)?;
    assert!(store.get("").await.is_err());
    assert!(store.put("", "value").await.is_err());
    assert!(store.put("key", "").await.is_err());
    assert!(store.delete("").await.is_err());
    assert!(store.accounts().await?.is_empty());
    assert!(store.get("missing").await?.is_none());
    assert!(!store.delete("missing").await?);
    let mut tasks = tokio::task::JoinSet::new();
    for index in 0..8 {
        let s = store.clone();
        tasks.spawn(async move { s.put(&format!("account{index}"), "mock-value").await });
    }
    while let Some(task) = tasks.join_next().await {
        task??;
    }
    assert_eq!(store.accounts().await?.len(), 8);
    store.put("account1", "updated").await?;
    store.index("account1").await?;
    let reopened = Store::isolated(dir.path(), None)?;
    assert_eq!(*reopened.get("account1").await?.unwrap(), "updated");
    assert!(reopened.delete("account1").await?);
    assert_eq!(store.accounts().await?.len(), 7);
    assert!(store.get("account1").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn native_index_never_exposes_marker_or_overwrites_existing_file_data() -> Result<()> {
    let temp = tempdir()?;
    let dir = temp.path().join("config");
    let file = Store::isolated(&dir, None)?;
    file.put("in-file", "local").await?;
    let chain = MemoryChain::default();
    chain.put("existing", "before")?;
    chain.put("unindexed", "legacy")?;
    let store = Store::isolated(&dir, Some(Box::new(chain)))?;
    // Older sessions can exist in the keychain without a local index entry.
    let before = fs::read(dir.join("secrets.enc"))?;
    assert!(store.delete("unindexed").await?);
    assert!(store.get("unindexed").await?.is_none());
    assert_eq!(fs::read(dir.join("secrets.enc"))?, before);
    store.index("existing").await?;
    store.index("in-file").await?;
    store.put("new", "stored").await?;
    assert_eq!(store.accounts().await?, ["existing", "new", "in-file"]);
    assert_eq!(*store.get("new").await?.unwrap(), "stored");
    assert_eq!(*store.get("in-file").await?.unwrap(), "local");
    assert_eq!(*file.get("in-file").await?.unwrap(), "local");
    assert_eq!(file.accounts().await?, ["in-file"]);
    assert!(file.get("existing").await?.is_none());
    assert!(!file.delete("existing").await?);
    assert_eq!(
        *Records::load(&dir)?
            .get(&file.0.cipher, "existing")?
            .unwrap(),
        KEYCHAIN_ENTRY
    );
    assert!(store.delete("new").await?);
    assert!(!store.delete("new").await?);
    assert!(store.delete("in-file").await?);
    assert!(store.get("locked").await.is_err());
    assert!(store.put("unwritable", "synthetic").await.is_err());
    store.mark_migrated().await?;
    assert!(chrono::DateTime::parse_from_rfc3339(&fs::read_to_string(dir.join(MARKER))?).is_ok());
    let reopened = Store::isolated(&dir, Some(Box::<MemoryChain>::default()))?;
    assert_eq!(reopened.accounts().await?, ["existing"]);
    assert!(reopened.get("existing").await?.is_none());
    Ok(())
}

#[test]
fn migrate_plaintext_once_and_preserve_unmigratable_records() -> Result<()> {
    let temp = tempdir()?;
    let dir = temp.path();
    let path = dir.join("secrets.json");
    for invalid in [
        "{}",
        "invalid json",
        r#"{"key":"","invalid":null,"":"missing-account"}"#,
    ] {
        fs::write(&path, invalid)?;
        let store = Store::isolated(dir, None)?;
        assert!(store.0.accounts()?.is_empty());
        assert_eq!(fs::read_to_string(&path)?, invalid);
    }
    let original = json!({"alice":"credential1","bob":"credential2"});
    fs::write(&path, original.to_string())?;
    let store = Store::isolated(dir, None)?;
    assert!(!path.exists());
    assert_eq!(store.0.accounts()?, ["alice", "bob"]);
    assert_eq!(*store.0.get("bob")?.unwrap(), "credential2");
    assert!(!fs::read_to_string(dir.join("secrets.enc"))?.contains("credential1"));
    // Retrying after a completed file write must keep the actual credential,
    // even if cleanup of the legacy file previously failed.
    fs::write(&path, original.to_string())?;
    store.0.migrate_legacy()?;
    assert!(!path.exists());
    assert_eq!(*store.0.get("bob")?.unwrap(), "credential2");
    let partial =
        json!({"alice":"older","bob":"credential2","unwritable":"unavailable","carol":"ok"});
    fs::write(&path, partial.to_string())?;
    let store = Store::isolated(dir, Some(Box::<MemoryChain>::default()))?;
    assert_eq!(*store.0.get("alice")?.unwrap(), "credential1");
    assert_eq!(*store.0.get("carol")?.unwrap(), "ok");
    assert!(store.0.get("unwritable")?.is_none());
    assert_eq!(fs::read_to_string(&path)?, partial.to_string());
    Ok(())
}

#[test]
fn broken_storage_cannot_replace_or_delete_legacy_secrets() -> Result<()> {
    let temp = tempdir()?;
    let path = temp.path().join("secrets.json");
    fs::write(&path, r#"{"a":"synthetic"}"#)?;
    fs::write(temp.path().join("secrets.enc"), "bad data")?;
    let db = Store::isolated(temp.path(), None)?;
    assert!(path.exists());
    assert!(db.0.put("a", "new").is_err());
    assert!(db.0.delete("a").is_err());
    assert!(db.0.get("a").is_err());
    assert!(db.0.accounts().is_err());
    assert!(Store::isolated(&path, None).is_err());
    Ok(())
}

#[test]
fn backend_overrides_and_legacy_index_retry() -> Result<()> {
    for key in [
        "NSYTE_FORCE_ENCRYPTED_STORAGE",
        "NSYTE_DISABLE_KEYCHAIN",
        "NSYTE_TEST_MODE",
    ] {
        assert!(native_storage(false, &|name| name == key).is_none());
    }
    assert!(native_storage(true, &|_| false).is_none());
    // On desktop targets, constructing the adapter does not look up any item.
    #[cfg(any(target_os = "macos", windows))]
    assert!(native_storage(false, &|_| false).is_some());
    let dir = tempdir()?;
    let chain = MemoryChain::default();
    chain.put("existing", "session")?;
    let store = Store::isolated(dir.path(), Some(Box::new(chain)))?;
    store.0.migrate_legacy()?;
    fs::write(dir.path().join("secrets.json"), r#"{"existing":"session"}"#)?;
    store.0.migrate_legacy()?;
    assert!(!dir.path().join("secrets.json").exists());
    assert_eq!(
        *Records::load(dir.path())?
            .get(&store.0.cipher, "existing")?
            .unwrap(),
        KEYCHAIN_ENTRY
    );
    fs::write(dir.path().join("secrets.enc"), "invalid")?;
    assert_eq!(*store.0.get("existing")?.unwrap(), "session");
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn storage_does_not_follow_links_to_other_files() -> Result<()> {
    use std::os::unix::fs::symlink;
    let temp = tempdir()?;
    let dir = temp.path().join("vault");
    fs::create_dir(&dir)?;
    let outside = temp.path().join("untouched");
    let original = r#"{"account":"external"}"#;
    fs::write(&outside, original)?;
    symlink(&outside, dir.join("secrets.json"))?;
    let store = Store::isolated(&dir, None)?;
    assert!(store.accounts().await?.is_empty());
    assert!(dir.join("secrets.json").is_symlink());
    symlink(&outside, dir.join("secrets.enc"))?;
    assert!(store.get("account").await.is_err());
    assert!(store.put("account", "new").await.is_err());
    fs::remove_file(dir.join("secrets.enc"))?;
    fs::remove_file(dir.join("secrets.lock"))?;
    symlink(&outside, dir.join("secrets.lock"))?;
    assert!(store.put("account", "new").await.is_err());
    symlink(&outside, dir.join(MARKER))?;
    store.mark_migrated().await?;
    assert!(!dir.join(MARKER).is_symlink());
    assert_eq!(fs::read_to_string(outside)?, original);
    Ok(())
}
