//! Process-level fixtures captured from src/cli.ts (8a95c55) with Deno 2.9.9,
//! NO_COLOR=1, CI=1, no network permissions and stdin closed. Cargo only runs
//! the native binary. Keep stdout, stderr and the preview files independent.
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

const PROJECT: &str = include_str!("offline/project.json");
const MINIMAL: &str = r#"{"relays":["ws://127.0.0.1:3101"],"servers":["http://127.0.0.1:3201"]}"#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\xff";

struct Project(TempDir);

impl Project {
    fn new() -> Self {
        let dir = env::temp_dir();
        // Unix getcwd() resolves symlinks such as /var -> /private/var on macOS.
        // On Windows, canonicalize() would add a verbatim path prefix.
        #[cfg(unix)]
        let dir = dir.canonicalize().unwrap();
        Self(tempfile::tempdir_in(dir).unwrap())
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        let file = self.root().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, data).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        let mut command = Command::new(env!("CARGO_BIN_EXE_nsyte"));
        command
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .env_clear()
            .env("TOKIO_WORKER_THREADS", "1")
            .env("CI", "1")
            .env("NO_COLOR", "1")
            .env("NSYTE_DISABLE_KEYCHAIN", "true")
            .env("NSYTE_FORCE_ENCRYPTED_STORAGE", "true")
            .env("NSYTE_DISCOVERY_RELAYS", "")
            .env("NSYTE_BROADCAST_RELAYS", "")
            .env("NSYTE_DEFAULT_SERVERS", "");
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "TMPDIR",
            "TMP",
            "TEMP",
        ] {
            command.env(key, root);
        }
        // Keep coverage data from the child process, and Windows system paths.
        for key in ["LLVM_PROFILE_FILE", "SYSTEMROOT", "WINDIR"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        command
    }

    #[track_caller]
    fn run(&self, args: &[&str], code: i32, stderr: &str) -> String {
        let output = self.command(args).output().unwrap();
        let out = String::from_utf8(output.stdout).unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}\n{out}\n{err}");
        assert_eq!(err, stderr, "stderr of {args:?}");
        out
    }

    fn site() -> Self {
        let project = Self::new();
        project.write(".nsite/config.json", PROJECT);
        project.write("site/index.html", "<h1>Café</h1>\n");
        project
    }
}

#[path = "offline/config.rs"]
mod config;
#[path = "offline/deploy.rs"]
mod deploy;
#[path = "offline/scan.rs"]
mod scan;

#[test]
fn browse_rejects_redirected_stdio_before_opening_a_session() {
    let project = Project::new();
    let error = "Error in browse mode: An interactive terminal is required.";
    let stderr = format!("[ERROR] error-utils: {error}\nError: {error}\n");
    assert_eq!(project.run(&["browse"], 1, &stderr), "");
    assert!(!project.root().join(".nsite/config.json").exists());
}
