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
    fn install_secret_tool(path: &std::path::Path) -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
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
    command -p cat > "$file"
    ;;
  lookup) [ "$2 $3 $4 $5" = "service nsyte account one" ]; command -p cat "$file" ;;
  clear) [ "$2 $3 $4 $5" = "service nsyte account one" ]; command -p rm "$file" ;;
  *) exit 2 ;;
esac
"#;
        fs::write(path, MOCK)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn secret_service_uses_stdin_and_only_reads_account_attributes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let tool = SecretTool(temp.path().join("mock-secret-tool"));
        assert!(!tool.available());
        assert!(tool.accounts().is_empty());
        // Some emulators return an unsuccessful exit status for a missing tool.
        // An invalid executable path always fails before a child can spawn.
        let malformed = SecretTool("secret-tool\0".into());
        assert!(malformed.accounts().is_empty());
        install_secret_tool(&tool.0)?;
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

    #[cfg(test)]
    #[tokio::test]
    async fn secret_service_in_a_private_session() -> Result<()> {
        use crate::bunker::Store;
        use std::env;
        const CHILD: &str = "NSYTE_SECRET_SERVICE_TEST_HOME";
        if let Some(home) = env::var_os(CHILD) {
            let home = PathBuf::from(home);
            for name in ["HOME", "XDG_CONFIG_HOME", "PATH"] {
                assert_eq!(env::var_os(name).as_deref(), Some(home.as_os_str()));
            }
            assert!(home.join("secret-tool").is_file());
            assert_eq!(env::var("USER")?, "nsyte-test-user");
            #[cfg(target_os = "linux")]
            if env::var("DBUS_SESSION_BUS_ADDRESS")?.is_empty() {
                // A headless shell can have secret-tool installed but no session.
                assert!(super::detect().is_none());
                return Ok(());
            }
            #[cfg(target_os = "linux")]
            let store = Store::open(false).await?;
            // Other Unix hosts can exercise the same subprocess protocol
            // without asking their native credential provider for anything.
            #[cfg(not(target_os = "linux"))]
            let store = Store::isolated(&home, Some(Box::new(SecretTool("secret-tool".into()))))?;
            let file = home.join("secret-tool.credential");
            assert!(store.accounts().await?.is_empty());
            store.put("one", "test-session").await?;
            assert_eq!(std::fs::read_to_string(&file)?, "test-session");
            assert_eq!(*store.get("one").await?.unwrap(), "test-session");
            assert_eq!(store.accounts().await?, ["one", "two"]);
            assert!(store.delete("one").await?);
            assert!(!file.exists());
            return Ok(());
        }

        // Configure a synthetic session in the child alone. The real
        // secret-tool is never on its search path, even if installed.
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        install_secret_tool(&home.join("secret-tool"))?;
        let mut command = Command::new(env::current_exe()?);
        command
            .current_dir(home)
            .args([
                "--exact",
                "bunker::keychain::linux::secret_service_in_a_private_session",
            ])
            .env(CHILD, home)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("PATH", home)
            .env("USER", "nsyte-test-user")
            .env_remove("NSYTE_TEST_MODE")
            .env_remove("NSYTE_DISABLE_KEYCHAIN")
            .env_remove("NSYTE_FORCE_ENCRYPTED_STORAGE");
        let mut check_session = |address: &str| -> Result<()> {
            let output = command.env("DBUS_SESSION_BUS_ADDRESS", address).output()?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
            Ok(())
        };
        check_session(&format!("unix:path={}/bus", home.display()))?;
        #[cfg(target_os = "linux")]
        check_session("")?;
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
