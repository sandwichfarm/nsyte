//! Shared storage for NIP-46 sessions. Native keychains hold the credential
//! itself and use the encrypted file as an index, especially on macOS.
use super::encrypted::{Cipher, Records, lock};
use super::keychain::{self, Keychain};
use crate::ui::Logger;
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use zeroize::Zeroizing;

const MARKER: &str = ".index-migration-done";
const KEYCHAIN_ENTRY: &str = "stored-in-keychain";

fn system_directory(os: &str, var: impl Fn(&str) -> Option<PathBuf>) -> Result<PathBuf> {
    let home = var(if os == "windows" {
        "USERPROFILE"
    } else {
        "HOME"
    })
    .context("Could not determine system config directory")?;
    Ok(match os {
        "linux" => var("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("nsite"),
        "macos" => home
            .join("Library")
            .join("Application Support")
            .join("nsyte"),
        "windows" => var("APPDATA")
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
            .join("nsite"),
        _ => home.join(".config").join("nsyte"),
    })
}

fn machine_identity(host: Option<&str>, os: &str, arch: &str, user: Option<&str>) -> String {
    let host = host.unwrap_or("fallback-host");
    let user = user.unwrap_or("default");
    // Deno.build.os reports "darwin" on macOS.
    let os = if os == "macos" { "darwin" } else { os };
    format!("{host}-{os}-{arch}-{user}")
}

fn native_storage(
    force_encrypted: bool,
    enabled: &dyn Fn(&str) -> bool,
) -> Option<Box<dyn Keychain>> {
    if force_encrypted
        || [
            "NSYTE_FORCE_ENCRYPTED_STORAGE",
            "NSYTE_DISABLE_KEYCHAIN",
            "NSYTE_TEST_MODE",
        ]
        .into_iter()
        .any(enabled)
    {
        None
    } else {
        keychain::detect()
    }
}

struct Backend {
    dir: PathBuf,
    cipher: Cipher,
    keychain: Option<Box<dyn Keychain>>,
}

impl Backend {
    fn open(force_encrypted: bool) -> Result<Self> {
        let env_path = |name: &str| {
            env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let dir = system_directory(env::consts::OS, env_path)?;
        let native = native_storage(force_encrypted, &|key| {
            env::var(key).as_deref() == Ok("true")
        });
        let host = hostname::get().ok();
        let user = ["USER", "USERNAME"]
            .iter()
            .filter_map(|k| env::var(k).ok())
            .find(|value| !value.is_empty());
        let identity = machine_identity(
            host.as_deref().and_then(std::ffi::OsStr::to_str),
            env::consts::OS,
            env::consts::ARCH,
            user.as_deref(),
        );
        Self::new(dir, identity, native)
    }

    fn new(dir: PathBuf, identity: String, keychain: Option<Box<dyn Keychain>>) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(&dir)
            .context("Failed to create system config directory")?;
        let db = Self {
            dir,
            cipher: Cipher::new(identity),
            keychain,
        };
        let log = Logger::new("secrets-manager");
        if db.dir.join("secrets.json").exists()
            && let Err(err) = db.migrate_legacy()
        {
            log.warn(format!("Failed to migrate legacy secrets: {err}"));
        }
        if db.keychain.is_some()
            && !db.dir.join(MARKER).exists()
            && Records::load(&db.dir).is_ok_and(|r| r.accounts().next().is_none())
        {
            log.warn("Keychain index needs to be rebuilt for multiple bunker support");
            log.warn("Run 'nsyte bunker migrate' to rebuild the index with your existing bunkers");
        }
        Ok(db)
    }

    fn migrate_legacy(&self) -> Result<()> {
        let path = self.dir.join("secrets.json");
        let _guard = lock(&self.dir)?;
        // Another process may have completed migration while acquiring the lock.
        if !path.try_exists()? {
            return Ok(());
        }
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Expected a regular secrets.json file"
        );
        let bytes = Zeroizing::new(fs::read(&path)?);
        let legacy: Map<String, Value> =
            serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid secrets.json"))?;
        if legacy.is_empty() {
            return Ok(());
        }
        let log = Logger::new("secrets-manager");
        let count = legacy.len();
        log.info(format!("Found {count} legacy secrets to migrate"));
        let mut records = Records::load(&self.dir)?;
        let mut migrated = 0;
        for (account, value) in legacy {
            let Value::String(value) = value else {
                continue;
            };
            let value = Zeroizing::new(value);
            if account.is_empty() || value.is_empty() {
                continue;
            }
            // A partial migration may have been followed by a newer login.
            // Never replace a different stored credential on a retry.
            match self.get(&account) {
                Ok(Some(current)) if *current == *value => {
                    // A previous attempt can commit to the keychain before an
                    // index write fails. Repair that index during the retry.
                    if self.keychain.is_some() && !records.accounts().any(|key| key == account) {
                        records.put(&self.cipher, &account, KEYCHAIN_ENTRY)?;
                    }
                    migrated += 1;
                }
                Ok(None) if self.write(&account, &value, &mut records).is_ok() => migrated += 1,
                _ => {}
            }
        }
        if migrated > 0 {
            records.save(&self.dir)?;
        }
        if migrated == count {
            fs::remove_file(path)?;
            log.info(format!(
                "Successfully migrated all {migrated} secrets to secure storage"
            ));
        } else {
            log.warn(format!("Only migrated {migrated} out of {count} secrets"));
        }
        Ok(())
    }

    fn accounts(&self) -> Result<Vec<String>> {
        let native = self
            .keychain
            .as_ref()
            .map(|chain| chain.accounts())
            .unwrap_or_default();
        let records = Records::load(&self.dir)?;
        let indexed = records.accounts().filter(|key| {
            // Never return the index marker as a credential in file-only mode.
            self.keychain.is_some()
                || !matches!(
                    records.get(&self.cipher,key), Ok(Some(s)) if s.as_str()==KEYCHAIN_ENTRY
                )
        });
        Ok(crate::unique(
            native.into_iter().chain(indexed.map(str::to_owned)),
        ))
    }

    fn write(&self, account: &str, value: &str, records: &mut Records) -> Result<()> {
        if let Some(keychain) = &self.keychain {
            keychain.put(account, value)?;
            records.put(&self.cipher, account, KEYCHAIN_ENTRY)
        } else {
            records.put(&self.cipher, account, value)
        }
    }

    fn put(&self, account: &str, value: &str) -> Result<()> {
        ensure!(
            !account.is_empty() && !value.is_empty(),
            "Invalid bunker credential"
        );
        let _guard = lock(&self.dir)?;
        let mut records = Records::load(&self.dir)?;
        self.write(account, value, &mut records)?;
        records.save(&self.dir)
    }

    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>> {
        ensure!(!account.is_empty(), "Invalid bunker pubkey");
        if let Some(keychain) = &self.keychain
            && let Some(value) = keychain.get(account)?
        {
            return Ok(Some(value));
        }
        Ok(Records::load(&self.dir)?
            .get(&self.cipher, account)?
            .filter(|s| s.as_str() != KEYCHAIN_ENTRY))
    }

    fn delete(&self, account: &str) -> Result<bool> {
        ensure!(!account.is_empty(), "Invalid bunker pubkey");
        let _guard = lock(&self.dir)?;
        let mut records = Records::load(&self.dir)?;
        let stored = records.get(&self.cipher, account)?;
        let removed = match &self.keychain {
            Some(keychain) => keychain.delete(account)?,
            None => false,
        };
        let file_entry = stored
            .as_ref()
            .is_some_and(|s| s.as_str() != KEYCHAIN_ENTRY);
        if (removed || file_entry) && records.delete(account) {
            records.save(&self.dir)?;
        }
        Ok(removed || file_entry)
    }

    fn index(&self, account: &str) -> Result<()> {
        let _guard = lock(&self.dir)?;
        let mut records = Records::load(&self.dir)?;
        // An encrypted credential is already indexed. Never replace its only
        // copy with the keychain marker, even when migrating explicitly.
        if self.keychain.is_some() && !records.accounts().any(|k| k == account) {
            records.put(&self.cipher, account, KEYCHAIN_ENTRY)?;
            records.save(&self.dir)?;
        }
        Ok(())
    }
}

/// Run keychain prompts, file locks and PBKDF2 away from async relay workers.
#[derive(Clone)]
pub(super) struct Store(Arc<Backend>);

impl Store {
    pub async fn open(force_encrypted: bool) -> Result<Self> {
        let db = tokio::task::spawn_blocking(move || Backend::open(force_encrypted)).await??;
        Ok(Self(Arc::new(db)))
    }

    #[cfg(test)]
    pub fn isolated(dir: &std::path::Path, keychain: Option<Box<dyn Keychain>>) -> Result<Self> {
        Ok(Self(Arc::new(Backend::new(
            dir.to_owned(),
            "test-host".into(),
            keychain,
        )?)))
    }

    async fn call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Backend) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || op(&db)).await?
    }

    pub async fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>> {
        let key = account.to_owned();
        self.call(move |db| db.get(&key)).await
    }

    pub async fn put(&self, account: &str, value: &str) -> Result<()> {
        let key = account.to_owned();
        let value = Zeroizing::new(value.to_owned());
        self.call(move |db| db.put(&key, &value)).await
    }

    pub async fn delete(&self, account: &str) -> Result<bool> {
        let key = account.to_owned();
        self.call(move |db| db.delete(&key)).await
    }

    pub async fn accounts(&self) -> Result<Vec<String>> {
        self.call(Backend::accounts).await
    }

    pub async fn index(&self, account: &str) -> Result<()> {
        let key = account.to_owned();
        self.call(move |db| db.index(&key)).await
    }

    pub async fn mark_migrated(&self) -> Result<()> {
        let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.call(move |db| {
            use std::io::Write;
            let mut marker = tempfile::NamedTempFile::new_in(&db.dir)?;
            marker.write_all(stamp.as_bytes())?;
            marker.persist(db.dir.join(MARKER))?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
#[path = "storage_tests.rs"]
pub(super) mod tests;
