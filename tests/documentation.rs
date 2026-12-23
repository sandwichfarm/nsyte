//! Checks the published examples and reference against the native CLI.
use regex::Regex;
use std::{collections::BTreeSet, fs, path::Path, process::Command};

fn read(path: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
        .unwrap_or_else(|error| panic!("{path}: {error}"))
        .replace("\r\n", "\n")
}

fn help(command: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nsyte"))
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env_remove("FORCE_COLOR")
        .args(command.split_whitespace())
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success(), "nsyte {command} --help failed");
    nsyte::ui::strip_ansi(std::str::from_utf8(&output.stdout).unwrap())
}

fn documented_options(page: &str) -> BTreeSet<String> {
    let doc = read(&format!("docs/usage/commands/{page}.md"));
    let flag = Regex::new(r"--[a-z][a-z0-9-]*").unwrap();
    let mut flags = BTreeSet::new();
    // Only inline code in Options and Arguments sections defines the reference.
    for section in doc.split("\n## ").skip(1) {
        let heading = section.lines().next().unwrap();
        if !heading.ends_with("Options") && !heading.ends_with("Arguments") {
            continue;
        }
        for span in section
            .lines()
            .flat_map(|line| line.split('`').skip(1).step_by(2))
        {
            flags.extend(flag.find_iter(span).map(|m| m.as_str().to_owned()));
        }
    }
    flags
}

#[test]
fn command_pages_match_native_options() {
    let option = Regex::new(r"(?m)^ +(?:-[A-Za-z], +)?(--[a-z][a-z0-9-]*)\b").unwrap();
    let flags = |help: &str| {
        option
            .captures_iter(help)
            .map(|m| m[1].to_owned())
            .filter(|s| !matches!(s.as_str(), "--version" | "--help"))
            .collect::<BTreeSet<_>>()
    };
    let root = help("");
    let globals = flags(&root);
    assert_eq!(documented_options("_global-options"), globals);

    let (_, commands) = root.split_once("Commands:\n").unwrap();
    let name = Regex::new(r"(?m)^  ([a-z][a-z0-9-]*)[, ]").unwrap();
    assert!(name.is_match(commands));
    for command in name.captures_iter(commands) {
        let command = &command[1];
        let page = if command == "list" { "ls" } else { command };
        let mut actual = flags(&help(command));
        if command == "bunker" {
            actual.extend(flags(&help("bunker connect")));
            // The parser also accepts this compatibility form, absent from --help.
            let args = nsyte::Args::parse_from(["bunker", "connect", "--no-persist"]).unwrap();
            assert!(args.flag("no-persist"));
            actual.insert("--no-persist".into());
        }
        actual.retain(|flag| !globals.contains(flag));
        let mut documented = documented_options(page);
        documented.retain(|flag| !globals.contains(flag));
        assert_eq!(documented, actual, "nsyte {command}");
    }
}

#[test]
fn complete_configuration_examples_load() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.json");
    let block = Regex::new(r"(?ms)^`{3}json\n(.*?)^`{3}").unwrap();
    for path in [
        "README.md",
        "skills/nsyte/SKILL.md",
        "docs/usage/configuration.md",
        "docs/usage/commands/init.md",
        "docs/usage/commands/validate.md",
    ] {
        let doc = read(path);
        let mut count = 0;
        for example in block.captures_iter(&doc) {
            let json = &example[1];
            // Some examples illustrate only a single field or an invalid fragment.
            if !(json.contains("\"relays\"") && json.contains("\"servers\"")) {
                continue;
            }
            let line = doc[..example.get(1).unwrap().start()].lines().count() + 1;
            fs::write(&config, json).unwrap();
            nsyte::config::read(&config)
                .unwrap_or_else(|e| panic!("{path}:{line}: {e:#}"))
                .expect("missing config");
            count += 1;
        }
        assert!(count > 0, "missing complete configuration in {path}");
    }
}

#[test]
fn download_instructions_keep_stable_and_next_separate() {
    let install = "curl -fsSL https://nsyte.run/get/install.sh | bash";
    let website = read("website/src/index.html");
    assert!(website.contains(&format!("<code>{install}</code>")));
    assert!(website.contains(&format!("data-copy=\"{install}\"")));
    assert!(website.contains("https://nsyte.run/rust/"));
    let readme = read("README.md");
    assert!(readme.contains(install));
    assert!(readme.contains("https://nsyte.run/rust/docs/"));
    let preview = read("website/src/next.html");
    assert!(preview.contains("/rust/docs/installation/"));
    assert!(!preview.contains(install));
    let landing = read("docs/.vitepress/theme/components/DocsLanding.vue");
    assert!(landing.contains("withBase('/installation')"));
    assert!(!landing.contains(install));
    let instructions = read("docs/installation.md");
    assert!(instructions.contains("https://nsyte.run/rust/"));
    assert!(instructions.contains("nsyte-next --version"));
    assert!(instructions.contains(&format!("{install} -s -- --force")));
}
