//! Interactive CLI contracts. Every screen is produced by the compiled nsyte
//! process in a fresh home directory, with all relay traffic on loopback.
#[path = "network/relay.rs"]
mod relay;
#[path = "terminal/session.rs"]
mod session;

use std::{fs, path::Path};

use serde_json::{Value, json};
use session::{BACKSPACE, CTRL_C, DOWN, ENTER, ESC, Terminal, UP};
use tempfile::{TempDir, tempdir};

const CONFIG: &str = ".nsite/config.json";
const BLOSSOM: &str = "http://127.0.0.1:1";

fn project(config: Value) -> TempDir {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join(".nsite")).unwrap();
    fs::write(dir.path().join(CONFIG), config.to_string()).unwrap();
    dir
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn enter_test_key(tty: &mut Terminal) {
    tty.expect("Use an existing private key");
    tty.send(DOWN);
    tty.send(ENTER);
    tty.expect("private key (nsec/hex)");
    tty.send(relay::SEC);
    tty.expect(&"*".repeat(relay::SEC.len()));
    assert!(!tty.screen().contents().contains(relay::SEC));
    tty.send(ENTER);
}

#[path = "terminal/authentication.rs"]
mod authentication;
#[path = "terminal/browse.rs"]
mod browse;
#[path = "terminal/config.rs"]
mod config;
#[path = "terminal/deploy.rs"]
mod deploy;
#[path = "terminal/dry_run.rs"]
mod dry_run;
