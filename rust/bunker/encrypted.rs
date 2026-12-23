//! Compatibility with the WebCrypto v1 `secrets.enc` file. The machine identity
//! and public salt are part of the existing format. Prefer the OS keychain.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rand::{RngCore, rngs::OsRng};
use ring::{aead, pbkdf2};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

const PREFIX: &str = "nsyte:";
const SALT: &[u8] = b"nsyte-encrypted-storage-v1";

pub(super) struct Cipher {
    identity: String,
    key: OnceLock<aead::LessSafeKey>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    salt: String,
    iv: String,
    data: String,
    tag: String,
}

impl Cipher {
    pub fn new(identity: String) -> Self {
        Self {
            identity,
            key: OnceLock::new(),
        }
    }

    fn key(&self) -> &aead::LessSafeKey {
        self.key.get_or_init(|| {
            let mut raw = Zeroizing::new([0u8; 32]);
            pbkdf2::derive(
                pbkdf2::PBKDF2_HMAC_SHA256,
                NonZeroU32::new(100_000).unwrap(),
                SALT,
                self.identity.as_bytes(),
                raw.as_mut(),
            );
            let key = aead::UnboundKey::new(&aead::AES_256_GCM, raw.as_ref())
                .expect("32-byte AES-256 key");
            aead::LessSafeKey::new(key)
        })
    }

    fn encrypt(&self, value: &str) -> Result<Record> {
        let mut iv = [0; 12];
        let mut salt = [0; 32];
        OsRng.try_fill_bytes(&mut iv)?;
        OsRng.try_fill_bytes(&mut salt)?;
        let mut data = Zeroizing::new(value.as_bytes().to_vec());
        let tag = self
            .key()
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key(iv),
                aead::Aad::from(&salt),
                &mut data,
            )
            .ok()
            .context("Failed to encrypt bunker credential")?;
        Ok(Record {
            salt: STANDARD.encode(salt),
            iv: STANDARD.encode(iv),
            data: STANDARD.encode(&data),
            tag: STANDARD.encode(tag),
        })
    }

    fn decrypt(&self, entry: Record) -> Result<Zeroizing<String>> {
        let salt = STANDARD.decode(entry.salt)?;
        let iv = STANDARD.decode(entry.iv)?;
        let tag = STANDARD.decode(entry.tag)?;
        ensure!(
            salt.len() == 32 && tag.len() == 16,
            "Invalid encrypted credential"
        );
        let iv = aead::Nonce::try_assume_unique_for_key(&iv)
            .map_err(|_| anyhow!("Invalid encrypted credential IV"))?;
        let mut bytes = Zeroizing::new(STANDARD.decode(entry.data)?);
        bytes.extend_from_slice(&tag);
        let plaintext = self
            .key()
            .open_in_place(iv, aead::Aad::from(salt), &mut bytes)
            .map_err(|_| anyhow!("Could not decrypt bunker credential on this system"))?;
        Ok(Zeroizing::new(std::str::from_utf8(plaintext)?.to_owned()))
    }
}

/// Keep each entry opaque until requested. A damaged record must not prevent
/// access to the other accounts, or be dropped when another account is saved.
#[derive(Serialize, Deserialize)]
pub(super) struct Records {
    version: u64,
    credentials: Map<String, Value>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Records {
    pub fn load(dir: &Path) -> Result<Self> {
        // On Windows a regular file in place of the parent directory also
        // produces NotFound. Only a missing credential file means an empty store.
        ensure!(dir.is_dir(), "Expected a credential storage directory");
        let path = dir.join("secrets.enc");
        ensure!(!path.is_symlink(), "Expected a regular secrets.enc file");
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    credentials: Map::new(),
                    extra: Map::new(),
                });
            }
            Err(e) => return Err(e.into()),
        };
        let records: Self =
            serde_json::from_reader(file).context("Failed to load encrypted storage")?;
        ensure!(
            records.version == 1,
            "Unsupported encrypted storage version"
        );
        Ok(records)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        // NamedTempFile creates a private file (0600 on Unix). Replacing a
        // complete file leaves the previous version intact on a write failure.
        let mut temp = NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join("secrets.enc"))?;
        Ok(())
    }

    pub fn accounts(&self) -> impl Iterator<Item = &str> {
        self.credentials
            .keys()
            .filter_map(|k| k.strip_prefix(PREFIX))
    }

    pub fn get(&self, cipher: &Cipher, account: &str) -> Result<Option<Zeroizing<String>>> {
        self.credentials
            .get(&format!("{PREFIX}{account}"))
            .map(|record| {
                // Serde type errors can include the actual value. Keep a
                // malformed credential out of errors and diagnostic logs.
                let entry = serde_json::from_value(record.clone())
                    .ok()
                    .context("Invalid encrypted credential")?;
                cipher.decrypt(entry)
            })
            .transpose()
    }

    pub fn put(&mut self, cipher: &Cipher, account: &str, value: &str) -> Result<()> {
        let encrypted = cipher.encrypt(value)?;
        self.credentials.insert(
            format!("{PREFIX}{account}"),
            serde_json::to_value(encrypted)?,
        );
        Ok(())
    }

    pub fn delete(&mut self, account: &str) -> bool {
        self.credentials
            .shift_remove(&format!("{PREFIX}{account}"))
            .is_some()
    }
}

/// Hold a separate lock across each complete read/modify/replace operation.
pub(super) fn lock(dir: &Path) -> Result<File> {
    let path = dir.join("secrets.lock");
    ensure!(!path.is_symlink(), "Expected a regular secrets.lock file");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .truncate(false)
        .create(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    // Generated independently using the original Deno WebCrypto parameters,
    // a synthetic machine identity, IV 0..11 and additional data 12..43.
    fn webcrypto() -> Value {
        json!({
            "salt": "DA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKis=",
            "iv": "AAECAwQFBgcICQoL",
            "data": "u1jKF0e0DFh/RWeaYQIgmj3YdcV22g==",
            "tag": "hkbOIvStB5GFoKXhELtuPA=="
        })
    }

    fn test_key() -> Cipher {
        Cipher::new("test-host-darwin-aarch64-alice".into())
    }

    #[test]
    fn reads_webcrypto_and_rejects_modified_records() -> Result<()> {
        let key = test_key();
        let entry = || serde_json::from_value(webcrypto()).unwrap();
        assert_eq!(*key.decrypt(entry())?, "mock-bunker-connection");
        assert!(Cipher::new("other".into()).decrypt(entry()).is_err());
        for field in ["salt", "iv", "data", "tag"] {
            for change in ["", "invalid!", "same-length"] {
                let mut record = webcrypto();
                record[field] = match change {
                    "same-length" => {
                        let mut bytes = STANDARD.decode(record[field].as_str().unwrap())?;
                        bytes[0] ^= 0x80;
                        Value::String(STANDARD.encode(bytes))
                    }
                    val => Value::String(val.into()),
                };
                assert!(key.decrypt(serde_json::from_value(record)?).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn writes_private_files_with_fresh_nonce_and_salt() -> Result<()> {
        let temp = tempdir()?;
        let key = test_key();
        let mut db = Records::load(temp.path())?;
        let credential = "value with spaces and 🗝️";
        db.put(&key, "b", credential)?;
        db.put(&key, "a", credential)?;
        db.save(temp.path())?;
        let path = temp.path().join("secrets.enc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        }
        assert!(!fs::read_to_string(path)?.contains(credential));
        let mut db = Records::load(temp.path())?;
        assert_eq!(db.accounts().collect::<Vec<_>>(), ["b", "a"]);
        for field in ["salt", "iv", "data", "tag"] {
            assert_ne!(
                db.credentials["nsyte:b"][field],
                db.credentials["nsyte:a"][field]
            );
        }
        assert_eq!(*db.get(&key, "a")?.unwrap(), credential);
        assert!(db.get(&key, "absent")?.is_none());
        assert!(!db.delete("absent"));
        assert!(db.delete("a"));
        db.save(temp.path())?;
        assert_eq!(
            Records::load(temp.path())?.accounts().collect::<Vec<_>>(),
            ["b"]
        );
        Ok(())
    }

    #[test]
    fn ignores_other_services_and_preserves_unreadable_entries() -> Result<()> {
        let temp = tempdir()?;
        let path = temp.path().join("secrets.enc");
        let original = json!({
            "version":1, "custom": ["extension"],
            "credentials":{"other:app":0,"nsyte:bad":"invalid","nsyte:ok":webcrypto()}
        });
        fs::write(&path, original.to_string())?;
        let db = Records::load(temp.path())?;
        assert_eq!(db.accounts().collect::<Vec<_>>(), ["bad", "ok"]);
        let key = test_key();
        assert!(db.get(&key, "bad").is_err());
        assert_eq!(*db.get(&key, "ok")?.unwrap(), "mock-bunker-connection");
        db.save(temp.path())?;
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(path)?)?, original);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_credential_file_is_not_treated_as_an_empty_store() -> Result<()> {
        // A socket cannot be opened as a file, even when tests run as root.
        let temp = tempdir()?;
        let path = temp.path().join("secrets.enc");
        let _socket = std::os::unix::net::UnixListener::bind(&path)?;
        let error = Records::load(temp.path()).err().unwrap();
        let cause = error.downcast_ref::<std::io::Error>().unwrap();
        assert_ne!(cause.kind(), ErrorKind::NotFound);
        assert!(path.exists());
        Ok(())
    }

    #[test]
    fn never_replaces_an_unrecognized_store() -> Result<()> {
        let temp = tempdir()?;
        let path = temp.path().join("secrets.enc");
        for bad in ["not json", "{}", r#"{"version":2,"credentials":{}}"#] {
            fs::write(&path, bad)?;
            assert!(Records::load(temp.path()).is_err());
            assert_eq!(fs::read_to_string(&path)?, bad);
        }
        assert!(Records::load(&path).is_err());
        assert!(lock(&path).is_err());
        Ok(())
    }
}
