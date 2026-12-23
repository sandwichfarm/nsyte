//! Exercise the real CLI against private, in-memory Nostr and Blossom servers.
//! Each invocation starts a new process. No home directory, user credentials,
//! public discovery relays, or external network services are required.
use std::{
    fs,
    process::{Output, Stdio},
    time::Duration,
};

use axum::http::Method;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{process::Command, time::timeout};

#[path = "network/blossom.rs"]
mod blossom;
#[path = "network/relay.rs"]
mod relay;

use blossom::{Blossom, hash};
use relay::{Relay, SEC, pubkey, sign};

const CREATED: u64 = 1_700_000_000;
const PAGE: &[u8] = b"<h1>Home</h1>\n";
const ASSET: &[u8] = b"\x00\xff\x80\x01\n";

struct Project {
    dir: TempDir,
    relay: Relay,
    server: Blossom,
}

impl Project {
    async fn new() -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
            relay: Relay::start().await,
            server: Blossom::start().await,
        };
        project.configure(json!({}));
        project
    }

    fn configure(&self, options: Value) {
        let mut config = json!({
            "relays": [self.relay.url],
            "servers": [self.server.url],
            "title": "Field notes",
            "description": "Notes from the test bench",
            "gatewayHostnames": ["nsite.test"],
        });
        config
            .as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        self.write(".nsite/config.json", config.to_string());
    }

    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.dir.path().join(path)).unwrap()
    }

    fn preview(&self, path: &str) -> Value {
        let template: Value = serde_json::from_slice(&self.read(path)).unwrap();
        assert!(template.get("sig").is_none());
        assert!(template.get("id").is_none());
        template
    }

    fn seed_site(&self, name: Option<&str>) -> Value {
        let mut tags = json!([
            ["path", "/index.html", self.server.seed(PAGE)],
            ["path", "/assets/picture.bin", self.server.seed(ASSET)],
            ["server", self.server.url],
            ["relay", self.relay.url],
            ["title", "Field notes"],
            ["description", "A test site"],
            ["client", "test fixture"],
        ]);
        if let Some(name) = name {
            tags.as_array_mut().unwrap().push(json!(["d", name]));
        }
        let event = sign(
            if name.is_some() { 35128 } else { 15128 },
            CREATED,
            tags,
            "original",
        );
        self.relay.seed(event.clone());
        event
    }

    fn published(&self) -> Vec<Value> {
        self.relay.state.lock().unwrap().published.clone()
    }

    fn last_event(&self, kind: u16) -> Value {
        self.published()
            .into_iter()
            .rev()
            .find(|event| event["kind"] == kind)
            .unwrap_or_else(|| panic!("no signed event of kind {kind} was accepted by the relay"))
    }

    fn command(&self, args: &[&str]) -> Command {
        let home = self.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_nsyte"));
        command
            .args(args)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .current_dir(home)
            .env_clear()
            // Tests run many independent CLI processes in parallel, even on large CI hosts.
            .env("TOKIO_WORKER_THREADS", "2")
            .env("NO_COLOR", "1")
            .env("PATH", home.join("bin"))
            .env("NSYTE_DISABLE_KEYCHAIN", "true")
            .env("NSYTE_FORCE_ENCRYPTED_STORAGE", "true")
            .env("NSYTE_DISCOVERY_RELAYS", &self.relay.url)
            .env("NSYTE_BROADCAST_RELAYS", &self.relay.url)
            .env("NSYTE_DEFAULT_SERVERS", &self.server.url);
        for var in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "TMPDIR",
            "TMP",
            "TEMP",
        ] {
            command.env(var, home);
        }
        // Keep instrumented child processes in cargo-llvm-cov's profile directory.
        for var in ["LLVM_PROFILE_FILE", "SYSTEMROOT", "WINDIR"] {
            if let Some(value) = std::env::var_os(var) {
                command.env(var, value);
            }
        }
        command
    }

    async fn run(&self, args: &[&str], code: i32) -> Output {
        let output = timeout(Duration::from_secs(45), self.command(args).output())
            .await
            .unwrap_or_else(|_| panic!("nsyte {} timed out", args[0]))
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stdout.contains(SEC) && !stderr.contains(SEC),
            "signing secret in CLI output"
        );
        assert_eq!(
            output.status.code(),
            Some(code),
            "nsyte {}\n{stdout}\n{stderr}",
            args[0]
        );
        output
    }

    async fn ok(&self, args: &[&str]) -> String {
        String::from_utf8(self.run(args, 0).await.stdout).unwrap()
    }

    async fn error(&self, args: &[&str]) -> String {
        let output = self.run(args, 1).await;
        String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
    }
}

fn tags(event: &Value, name: &str) -> Vec<Value> {
    event["tags"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t[0] == name)
        .cloned()
        .collect()
}

fn contains(output: &str, phrases: &[&str]) {
    for phrase in phrases {
        assert!(output.contains(phrase), "missing {phrase:?} in:\n{output}");
    }
}

#[path = "network/publish.rs"]
mod publish;

#[path = "network/transfer.rs"]
mod transfer;

#[path = "network/reads.rs"]
mod reads;

#[path = "network/snapshots.rs"]
mod snapshots;

#[path = "network/removal.rs"]
mod removal;

#[path = "network/gateway.rs"]
mod gateway;
