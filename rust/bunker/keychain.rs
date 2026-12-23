//! Native providers share the original nsyte service/account names. Passwords
//! are passed through the OS API or stdin, never through an argument list.
use anyhow::Result;
use zeroize::Zeroizing;

pub(super) trait Keychain: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>>;
    fn put(&self, account: &str, value: &str) -> Result<()>;
    fn delete(&self, account: &str) -> Result<bool>;
    fn accounts(&self) -> Vec<String>;
}

pub(super) fn detect() -> Option<Box<dyn Keychain>> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        Some(Box::new(desktop::Keyring(desktop::entry)))
    }
    #[cfg(target_os = "linux")]
    {
        let session = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        let tool = linux::SecretTool("secret-tool".into());
        (!session.is_empty() && tool.available()).then(|| Box::new(tool) as Box<dyn Keychain>)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

#[cfg(any(windows, test))]
fn windows_accounts(output: &str) -> Vec<String> {
    crate::unique(output.lines().filter_map(|line| {
        // cmdkey prints both "Target: nsyte:..." and
        // "Target: LegacyGeneric:target=nsyte:..." depending on Windows version.
        let line = line.trim();
        let key = line
            .strip_prefix("Target: nsyte:")
            .or_else(|| line.split_once("target=nsyte:").map(|(_, key)| key))?;
        (!key.trim().is_empty()).then(|| key.trim().to_owned())
    }))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod desktop {
    use super::*;
    use keyring::{Entry, Error};

    pub(super) struct Keyring(pub fn(&str) -> keyring::Result<Entry>);

    #[cfg(target_os = "macos")]
    pub(super) fn entry(account: &str) -> keyring::Result<Entry> {
        Entry::new("nsyte", account)
    }

    #[cfg(target_os = "windows")]
    pub(super) fn entry(account: &str) -> keyring::Result<Entry> {
        Entry::new_with_target(&format!("nsyte:{account}"), "nsyte", account)
    }

    impl Keychain for Keyring {
        fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>> {
            match (self.0)(account)?.get_password() {
                Ok(value) => Ok(Some(Zeroizing::new(value))),
                Err(Error::NoEntry) => Ok(None),
                Err(err) => Err(err.into()),
            }
        }

        fn put(&self, account: &str, value: &str) -> Result<()> {
            Ok((self.0)(account)?.set_password(value)?)
        }

        fn delete(&self, account: &str) -> Result<bool> {
            match (self.0)(account)?.delete_credential() {
                Ok(()) => Ok(true),
                Err(Error::NoEntry) => Ok(false),
                Err(err) => Err(err.into()),
            }
        }

        fn accounts(&self) -> Vec<String> {
            // macOS has no suitable service-scoped listing operation. Do not
            // dump the keychain. The encrypted index supplies the account list.
            #[cfg(target_os = "windows")]
            if let Ok(output) = std::process::Command::new("cmdkey").arg("/list").output()
                && output.status.success()
            {
                return windows_accounts(&String::from_utf8_lossy(&output.stdout));
            }
            Vec::new()
        }
    }

    // Constructing keyring metadata does not call any credential APIs.
    #[test]
    fn legacy_entry_names() -> Result<()> {
        let handle = entry("test-account")?;
        #[cfg(target_os = "macos")]
        {
            let item = handle
                .get_credential()
                .downcast_ref::<keyring::macos::MacCredential>()
                .unwrap();
            assert_eq!(item.service, "nsyte");
            assert_eq!(item.account, "test-account");
        }
        #[cfg(windows)]
        {
            let item = handle
                .get_credential()
                .downcast_ref::<keyring::windows::WinCredential>()
                .unwrap();
            assert_eq!(item.target_name, "nsyte:test-account");
            assert_eq!(item.username, "test-account");
        }
        Ok(())
    }

    #[test]
    fn native_operations_with_an_in_memory_credential() -> Result<()> {
        use keyring::mock::MockCredential;
        let ring = Keyring(|account| {
            let item = MockCredential::default();
            if account == "unavailable" {
                item.set_error(Error::Invalid("test".into(), "unavailable".into()));
            }
            let entry = Entry::new_with_credential(Box::new(item));
            if account == "known" {
                entry.set_password("fake")?;
            }
            Ok(entry)
        });
        assert!(ring.get("missing")?.is_none());
        assert_eq!(*ring.get("known")?.unwrap(), "fake");
        ring.put("new", "fake")?;
        assert!(ring.delete("known")?);
        assert!(!ring.delete("missing")?);
        assert!(ring.get("unavailable").is_err());
        assert!(ring.put("unavailable", "fake").is_err());
        assert!(ring.delete("unavailable").is_err());
        #[cfg(target_os = "macos")]
        assert!(ring.accounts().is_empty());
        Ok(())
    }
}

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux {
    use super::*;
    use anyhow::{Context, ensure};
    use std::{
        io::Write,
        path::PathBuf,
        process::{Command, Stdio},
    };

    pub(super) struct SecretTool(pub PathBuf);

    impl SecretTool {
        pub(super) fn available(&self) -> bool {
            Command::new(&self.0)
                .args(["search", "service", "nsyte-probe"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| matches!(status.code(), Some(0 | 1)))
        }
    }

    impl Keychain for SecretTool {
        fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>> {
            let output = Command::new(&self.0)
                .args(["lookup", "service", "nsyte", "account", account])
                .output()?;
            let bytes = Zeroizing::new(output.stdout);
            if !output.status.success() {
                return Ok(None);
            }
            let value = std::str::from_utf8(&bytes)?.trim();
            Ok((!value.is_empty()).then(|| Zeroizing::new(value.to_owned())))
        }

        fn put(&self, account: &str, value: &str) -> Result<()> {
            let mut child = Command::new(&self.0)
                .args([
                    "store",
                    "--label",
                    &format!("nsyte - {account}"),
                    "service",
                    "nsyte",
                    "account",
                    account,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let result = child
                .stdin
                .take()
                .context("Failed to open secret-tool input")?
                .write_all(value.as_bytes());
            let status = child.wait()?;
            result?;
            ensure!(
                status.success(),
                "Could not store bunker in Secret Service. Check your desktop keyring or use --force-encrypted-storage."
            );
            Ok(())
        }

        fn delete(&self, account: &str) -> Result<bool> {
            Ok(Command::new(&self.0)
                .args(["clear", "service", "nsyte", "account", account])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?
                .success())
        }

        fn accounts(&self) -> Vec<String> {
            let Ok(output) = Command::new(&self.0)
                .args(["search", "--all", "service", "nsyte"])
                .output()
            else {
                return Vec::new();
            };
            let bytes = Zeroizing::new(output.stdout);
            if !output.status.success() {
                return Vec::new();
            }
            crate::unique(
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter_map(|line| line.trim().strip_prefix("attribute.account = "))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
        }
    }

    #[cfg(test)]
    #[test]
    fn secret_service_uses_stdin_and_only_reads_account_attributes() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let temp = tempfile::tempdir()?;
        let tool = SecretTool(temp.path().join("mock-secret-tool"));
        assert!(!tool.available());
        assert!(tool.accounts().is_empty());
        const MOCK: &str = r#"#!/bin/sh
set -eu
file="$0.credential"
case "$1" in
  search)
    if [ "$2" = "service" ]; then [ "$3" = nsyte-probe ]; exit 1; fi
    [ "$2 $3 $4" = "--all service nsyte" ]
    [ -f "$file" ] || exit 1
    printf 'attribute.account = one\nsecret = private\nattribute.account = one\n  attribute.account = two\n'
    ;;
  store)
    [ "$#" = 7 ] && [ "$2" = "--label" ] && [ "$3" = "nsyte - one" ] && [ "$4 $5 $6 $7" = "service nsyte account one" ] || exit 1
    cat > "$file"
    ;;
  lookup) [ "$2 $3 $4 $5" = "service nsyte account one" ]; cat "$file" ;;
  clear) [ "$2 $3 $4 $5" = "service nsyte account one" ]; rm "$file" ;;
  *) exit 2 ;;
esac
"#;
        fs::write(&tool.0, MOCK)?;
        fs::set_permissions(&tool.0, fs::Permissions::from_mode(0o700))?;
        assert!(tool.available());
        assert!(tool.accounts().is_empty());
        assert!(tool.get("one")?.is_none());
        tool.put("one", "fake-value")?;
        assert_eq!(*tool.get("one")?.unwrap(), "fake-value");
        assert_eq!(tool.accounts(), ["one", "two"]);
        assert!(tool.delete("one")?);
        assert!(!tool.delete("one")?);
        assert!(tool.put("wrong", "invalid").is_err());
        Ok(())
    }
}

#[test]
fn filters_windows_credential_targets() {
    assert_eq!(
        windows_accounts(
            "Target: nsyte:one\r\n  Target: LegacyGeneric:target=nsyte:two\r\nTarget: nsyte:one\nTarget: other:three\nTarget: nsyte:\nUser: nsyte:unused"
        ),
        ["one", "two"]
    );
}
