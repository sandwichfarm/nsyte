//! Project configuration shared by the CLI, setup wizard and interactive editor.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};
use tempfile::NamedTempFile;

use crate::{
    Args, Config, Exit,
    ui::{Logger, cyan, dim, green, red, yellow},
};

mod editor;
mod json;
pub(crate) mod prompt;
mod validation;
mod wizard;

pub use validation::has_url_credentials;
use validation::{Issue, SCHEMA, suggestions, validate};
pub use wizard::{KeyChoice, choose_key, setup, setup_with_secret};

const DEFAULT_PATH: &str = ".nsite/config.json";
const DEFAULT_GATEWAY: &str = "nsite.lol";
const INVALID_JSON: &str = "Invalid JSON in configuration file";
const INVALID_CONFIG: &str = "Invalid configuration format";

/// The global --config option is resolved relative to the project directory.
pub fn path(args: &Args) -> PathBuf {
    args.get("config")
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_PATH)
        .into()
}

fn command_path(args: &Args, option: &str) -> Result<PathBuf> {
    match args.get(option).filter(|p| !p.is_empty()) {
        Some(custom) => Ok(custom.into()),
        None => Ok(std::env::current_dir()?.join(DEFAULT_PATH)),
    }
}

/// Read the optional project file. --no-config avoids accessing it entirely.
pub fn load(args: &Args) -> Result<Config> {
    if !args.flag("no-config")
        && let Some(config) = read(&path(args))?
    {
        return Ok(config);
    }
    Ok(Config {
        gateway_hostnames: vec![DEFAULT_GATEWAY.into()],
        ..Config::default()
    })
}

fn report_issues(issues: &[Issue]) {
    for issue in issues {
        eprintln!("  - {}: {}", issue.path, issue.message);
    }
    let tips = suggestions(issues);
    if !tips.is_empty() {
        println!("{}", yellow("\nSuggestions:"));
        for tip in tips {
            println!("  - {tip}");
        }
    }
}

/// Read and validate a config without losing the distinction between absent
/// files and malformed ones. The latter must never trigger automatic setup.
pub fn read(path: &Path) -> Result<Option<Config>> {
    read_file(path, ReadMode::Project)
}

/// Diagnostic commands can use partial projects, but print endpoint URLs
/// verbatim. Keep the same credential guard as regular project reads.
pub fn read_unvalidated(path: &Path) -> Result<Option<Config>> {
    let project = read_file(path, ReadMode::Diagnostic)?;
    if let Some(config) = &project {
        let mut endpoints = config.relays.iter().chain(&config.servers);
        ensure!(
            !endpoints.any(|url| has_url_credentials(url)),
            validation::CREDENTIALS_ERROR
        );
    }
    Ok(project)
}

/// Deployment examples use the default gateway only when the property is
/// absent. An explicit empty list suppresses example links.
pub fn read_with_gateway_default(path: &Path) -> Result<Option<Config>> {
    read_file(path, ReadMode::Deployment)
}

enum ReadMode {
    Project,
    Deployment,
    Diagnostic,
}

fn read_file(path: &Path, mode: ReadMode) -> Result<Option<Config>> {
    let log = Logger::new("config");
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            log.debug(format!("Project file not found at {}", path.display()));
            return Ok(None);
        }
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Failed to read project file: {}", path.display()));
        }
    };
    let value: Value = match json::parse(&source) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("{}", red("\nFailed to parse configuration file:"));
            eprintln!("{}", red(format!("  {error}")));
            eprintln!(
                "{}",
                yellow(format!(
                    "\nPlease ensure {} contains valid JSON.",
                    path.display()
                ))
            );
            log.error(format!("Failed to read project file: {INVALID_JSON}"));
            bail!(INVALID_JSON);
        }
    };
    let issues = match mode {
        ReadMode::Project | ReadMode::Deployment => validate(&value),
        ReadMode::Diagnostic => Vec::new(),
    };
    if !issues.is_empty() {
        eprintln!(
            "{}",
            red(format!(
                "\nConfiguration validation failed in {}:",
                path.display()
            ))
        );
        report_issues(&issues);
        println!(
            "{}",
            dim("\nYou can run 'nsyte validate' for more detailed validation information.")
        );
        log.error(format!("Failed to read project file: {INVALID_CONFIG}"));
        bail!(INVALID_CONFIG);
    }
    let default_gateways =
        matches!(mode, ReadMode::Deployment) && value.get("gatewayHostnames").is_none();
    let mut config: Config = serde_json::from_value(value)?;
    if default_gateways {
        config.gateway_hostnames.push(DEFAULT_GATEWAY.into());
    }
    Ok(Some(config))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Keep intentional project symlinks and the existing file's access mode.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let target = if path.is_symlink() {
        path.canonicalize()?
    } else {
        path.to_owned()
    };
    let permissions = fs::metadata(&target).ok().map(|file| file.permissions());
    replace_file(&target, bytes, permissions)
}

/// Write a complete file before renaming it into place. Backups are private
/// and replaced by name, never through an existing backup symlink.
fn replace_file(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    if let Some(permissions) = permissions {
        temp.as_file().set_permissions(permissions)?;
    }
    temp.persist(path)?;
    Ok(())
}

/// Retain the original property order and any explicitly chosen defaults.
/// Config omits defaults when serializing, so a change of bunker would
/// otherwise also remove fields such as id: null or publishProfile: false.
fn preserve_fields(value: &mut Value, previous: &[u8]) {
    let Ok(Value::Object(original)) = serde_json::from_slice(previous) else {
        return;
    };
    let incoming = value.as_object_mut().unwrap();
    let mut fields = Map::new();
    for (name, old) in original {
        let next = if let Some(new) = incoming.shift_remove(&name) {
            new
        } else {
            match name.as_str() {
                "id" if old.is_null() => Value::Null,
                "gatewayHostnames" => Value::Array(Vec::new()),
                "publishProfile" | "publishRelayList" | "publishServerList"
                | "publishAppHandler" => Value::Bool(false),
                _ => continue,
            }
        };
        fields.insert(name, next);
    }
    fields.append(incoming);
    *incoming = fields;
}

fn write_project(path: &Path, mut value: Value, update: bool) -> Result<()> {
    ensure!(
        path.to_string_lossy().ends_with(".json"),
        "Invalid config file path: {}. Config must be a .json file.",
        path.display()
    );
    if path.is_file() {
        let previous = fs::read(path)?;
        if update {
            preserve_fields(&mut value, &previous);
        }
        replace_file(&with_suffix(path, ".backup"), &previous, None)?;
    }
    write_atomic(path, &serde_json::to_vec_pretty(&value)?)?;
    Logger::new("config").success(format!("Project configuration saved to {}", path.display()));
    Ok(())
}

/// Persist a project and keep one previous version. Only a public key belongs
/// in bunkerPubkey, even if a legacy client supplied a full connection URI.
pub fn save(path: &Path, config: &Config) -> Result<()> {
    let mut value = serde_json::to_value(config)?;
    if let Some(key) = config.bunker_pubkey.as_deref() {
        let key = if key.starts_with("bunker://") {
            url::Url::parse(key)?
                .host_str()
                .context("Missing bunker public key")?
                .to_owned()
        } else {
            key.to_owned()
        };
        ensure!(
            key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()),
            "Bunker public key must be a 64-character hex string"
        );
        value["bunkerPubkey"] = key.into();
    }
    write_project(path, value, true)
}

/// Back up non-JSON config files on startup. A failed backup or a previous
/// backup with the same name leaves both the original and the backup intact.
pub fn cleanup(directory: &Path) -> Result<bool> {
    if !directory.is_dir() || directory.is_symlink() {
        return Ok(true);
    }
    let mut invalid = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_file()
            && name.starts_with("config")
            && !name.ends_with(".json")
            && !name.ends_with(".backup")
            && !name.ends_with(".invalid-backup")
        {
            invalid.push(entry.path());
        }
    }
    if invalid.is_empty() {
        return Ok(true);
    }
    invalid.sort();
    eprintln!(
        "{}",
        red("\n⚠️  Found invalid config files in .nsite directory:")
    );
    for file in &invalid {
        eprintln!("{}", yellow(format!("  - {}", file.display())));
    }
    eprintln!(
        "{}",
        yellow("\nnsyte uses config.json for configuration, not YAML or other formats.")
    );
    let log = Logger::new("config-cleanup");
    let mut cleaned = false;
    for file in invalid {
        let backup = with_suffix(&file, ".invalid-backup");
        // Hard links provide atomic no-clobber semantics on all supported
        // platforms. Both names live in the same directory.
        match fs::hard_link(&file, &backup).and_then(|_| fs::remove_file(&file)) {
            Ok(()) => {
                cleaned = true;
                log.info(format!(
                    "Removed invalid config file: {} (backup saved as {})",
                    file.display(),
                    backup.display()
                ));
            }
            Err(error) => log.error(format!("Failed to remove {}: {error}", file.display())),
        }
    }
    if cleaned {
        println!(
            "{}",
            green("\n✓ Invalid config files have been cleaned up.")
        );
        println!(
            "{}",
            dim("Backups were created with .invalid-backup extension.")
        );
    }
    Ok(cleaned)
}

fn validate_command(args: &Args) -> Result<()> {
    if args.flag("schema") {
        println!("{}", cyan("JSON Schema Location:"));
        println!("  Local: src/schemas/config.schema.json");
        println!("  URL: {}", SCHEMA["$id"].as_str().unwrap());
        println!(
            "\nYou can use this schema with VS Code or other editors for auto-completion and validation."
        );
        return Ok(());
    }
    let path = command_path(args, "file")?;
    if !path.exists() {
        eprintln!(
            "{}",
            red(format!("Configuration file not found: {}", path.display()))
        );
        println!(
            "{}",
            yellow("\nTip: Run 'nsyte init' to create a configuration file.")
        );
        return Err(Exit(1).into());
    }
    println!(
        "{}",
        cyan(format!("Validating configuration: {}\n", path.display()))
    );
    let source = fs::read_to_string(path).map_err(|e| {
        eprintln!("{}\n  {e}", red("Error reading configuration:"));
        Exit(1)
    })?;
    let value: Value = json::parse(&source).map_err(|e| {
        eprintln!("{}\n  {e}", red("Failed to parse JSON:"));
        Exit(1)
    })?;
    let issues = validate(&value);
    if !issues.is_empty() {
        eprintln!("{}", red("✗ Configuration is invalid!\n"));
        eprintln!("{}", red("Errors:"));
        report_issues(&issues);
        println!(
            "{}",
            dim("\nFor schema reference, run: nsyte validate --schema")
        );
        return Err(Exit(1).into());
    }
    let config: Config = serde_json::from_value(value)?;
    println!("{}", green("✓ Configuration is valid!\n"));
    println!("{}", cyan("Configuration Summary:"));
    println!("  Relays: {}", config.relays.len());
    println!("  Servers: {}", config.servers.len());
    if let Some(title) = config.title.filter(|s| !s.is_empty()) {
        println!("  Title: {title}");
    }
    if let Some(description) = config.description.filter(|s| !s.is_empty()) {
        println!("  Description: {description}");
    }
    if config.publish_app_handler
        && let Some(handler) = &config.app_handler
    {
        println!(
            "  App Handler: Enabled ({} kinds)",
            handler["kinds"].as_array().unwrap().len()
        );
    }
    println!("{}", dim("\nTips:"));
    if config.app_handler.is_none() {
        println!(
            "{}",
            dim("  - Consider adding 'appHandler' for better discoverability")
        );
    }
    Ok(())
}

/// Entrypoint for init, config and validate.
pub async fn run(args: &Args) -> Result<()> {
    match args.command.as_str() {
        "init" => wizard::init(args).await,
        "config" => editor::run(&command_path(args, "path")?).await,
        _ => validate_command(args),
    }
}

#[cfg(test)]
mod tests;
