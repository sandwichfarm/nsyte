use super::*;

#[test]
fn command_aliases_arguments_and_values_share_one_definition() {
    for command in ROOT.children {
        for name in std::iter::once(command.name).chain(command.aliases.iter().copied()) {
            let args = Args::parse_from([name, "--help"]).unwrap();
            assert_eq!(args.command, command.name);
            assert_eq!(args.handler, Handler::Help);
            let page = ui::strip_ansi(&usage(&args));
            assert!(page.contains(&format!("nsyte {}", command.name)));
            for option in command.options() {
                assert!(page.contains(&format!("--{}", option.name)));
            }
        }
    }
    let opts = Args::parse_from([
        "--config=cfg.json",
        "dpl",
        "dir",
        "-ivf",
        "--created-at",
        "0",
        "--concurrency=2",
        "--sec",
        "secret",
    ])
    .unwrap();
    assert_eq!(opts.pos(0), Some("dir"));
    assert_eq!(opts.pos(1), None);
    assert!(opts.flag("force") && opts.flag("non-interactive") && opts.flag("verbose"));
    assert_eq!(opts.get("config"), Some("cfg.json"));
    assert_eq!(opts.number("concurrency", 4), 2);
    assert_eq!(opts.number("other", 4), 4);
    assert_eq!(opts.timestamp(), 0);
    assert_eq!(
        opts.with("created-at", "2024-01-15T12:00Z").timestamp(),
        1705320000
    );
    assert!(!format!("{opts:?}").contains("secret"));
    let run = Args::parse_from([
        "rn",
        "-c",
        "file.json",
        "--cache-dir",
        "cache",
        "-p8081",
        "--no-cache",
        "--no-open",
    ])
    .unwrap();
    assert_eq!(run.get("config"), Some("file.json"));
    assert_eq!(run.get("cache-dir"), Some("cache"));
    assert_eq!(run.number("port", 0), 8081);
    assert!(run.flag("no-cache"));
    assert!(run.flag("no-open"));
    assert!(Args::default().timestamp() > 0);
}

#[test]
fn nested_commands_and_positional_secrets() {
    let args = Args::parse_from(["bunker", "migrate", "one", "two", "three"]).unwrap();
    assert_eq!(args.positional, ["migrate", "one", "two", "three"]);
    let args =
        Args::parse_from(["bunker", "connect", "bunker://sensitive", "--no-persist"]).unwrap();
    assert!(args.flag("no-persist"));
    assert!(!format!("{args:?}").contains("sensitive"));
    let args = Args::parse_from(["scan", "--", "--verbose"]).unwrap();
    assert!(args.positional.is_empty());
    assert!(!args.flag("verbose"));
    assert_eq!(Args::parse_from(["get", "-"]).unwrap().pos(0), Some("-"));
}

#[test]
fn invalid_options_never_dispatch_or_log_secrets() {
    for (args, expected) in [
        (&["--garb"][..], "Did you mean option \"--help\"?"),
        (&["deploy", "-x"], "Unknown option \"-x\""),
        (&["deploy", "--force=true"], "doesn't take a value"),
        (&["serve", "--port", "abc"], "must be of type \"number\""),
        (
            &["deploy", "--no-config", "--config", "a"],
            "can only occur once",
        ),
        (
            &["snapshot", "--no-title", "--no-title"],
            "Option \"--no-title\" can only occur once",
        ),
        (
            &["snapshot", "--title", "example", "--no-title"],
            "can only occur once",
        ),
        (&["--created-at", "invalid"], "Invalid --created-at value"),
        (&["bunker", "hello"], "Unknown command"),
        (&["scan", "--verbose", "--help"], "cannot be combined"),
        (&["get"], "Missing argument(s): remote-path"),
        (&["get", "foo", "bar"], "Too many arguments"),
        (&["init", "file"], "No arguments allowed"),
        (&["deploy", "--sec"], "Missing value"),
    ] {
        let error = Args::parse_from(args).unwrap_err().to_string();
        assert!(error.contains(expected), "{args:?}: {error}");
    }
    let secret = "f".repeat(64);
    let error = Args::parse_from(["--created-at", &secret]).unwrap_err();
    assert!(!error.to_string().contains(&secret));
}

#[test]
fn groups_show_help_until_a_command_is_chosen() {
    assert_eq!(Args::default().handler, Handler::Help);
    assert_eq!(Args::parse_from(["bunker"]).unwrap().handler, Handler::Help);
    assert_eq!(
        Args::parse_from(["bunker", "list"]).unwrap().handler,
        Handler::Bunker
    );
    assert_eq!(
        Args::parse_from(["list"]).unwrap().handler,
        Handler::Listing
    );
}

#[test]
fn numeric_options_are_typed_and_have_consistent_defaults() {
    for (name, key, short, field, value) in [
        ("deploy", "concurrency", 'c', "number", "4"),
        ("run", "port", 'p', "port", "6798"),
        ("serve", "port", 'p', "port", "8080"),
    ] {
        let expected = option(key, "").number(field).short(short).default(value);
        let spec = ROOT
            .child(name)
            .unwrap()
            .options()
            .find(|o| o.name == key)
            .unwrap();
        assert_eq!(spec.short, expected.short);
        assert_eq!(spec.numeric, expected.numeric);
        assert_eq!(spec.value, expected.value);
        assert_eq!(spec.default, expected.default);
    }
    assert!(Args::parse_from(["deploy", "-ix"]).is_err());
    assert!(Args::parse_from(["serve", "-p8081"]).is_ok());
    let error = Args::parse_from(["deploy", "site", "--name", ""]).unwrap_err();
    assert_eq!(error.to_string(), "Missing value for option \"--name\".");
}

#[test]
fn config_cleanup_is_nonfatal_whether_changed_unchanged_or_denied() {
    report_cleanup(Ok(false));
    report_cleanup(Ok(true));
    report_cleanup(Err(std::io::Error::from(
        std::io::ErrorKind::PermissionDenied,
    )
    .into()));
}

#[test]
fn numbers_are_normalized_before_command_validation() {
    for (spelling, expected) in [
        ("+8080.0", "8080"),
        ("   8e3  ", "8000"),
        ("-0", "0"),
        (" ", "0"),
        ("0x1F90", "8080"),
        ("0O10", "8"),
        ("0b1001", "9"),
    ] {
        let parsed = Args::parse_from(["serve", "-p", spelling]).unwrap();
        assert_eq!(parsed.get("port"), Some(expected));
    }
    for (spelling, expected) in [("-2", 0), ("3.5", 3), ("2e1", 20)] {
        let parsed = Args::parse_from(["deploy", ".", "--concurrency", spelling]).unwrap();
        assert_eq!(parsed.number("concurrency", 4), expected);
    }
    for invalid in ["NaN", "inf", "1e999", "0o8", "0b2", "0xGG", "nine"] {
        let message = Args::parse_from(["serve", "-p", invalid])
            .unwrap_err()
            .to_string();
        assert_eq!(
            message,
            format!("Option \"--port\" must be of type \"number\", but got \"{invalid}\".")
        );
    }
}

#[test]
fn cliffy_short_flags_and_standalone_options() {
    for (args, message) in [
        (
            &["--version", "--config", "site.json"][..],
            "Option \"--version\" cannot be combined",
        ),
        (
            &["--help", "deploy", "-i"],
            "Option \"--help\" cannot be combined",
        ),
        (&["-v"], "Did you mean option \"-V\"?"),
        (&["--v"], "Invalid option \"--v\"."),
        (&["---help"], "Invalid option \"---help\"."),
        (
            &["deploy", "-f=true"],
            "Option \"--force\" doesn't take a value",
        ),
        (
            &["deploy", "--config", "local", "--no-config"],
            "Option \"--config\" can only occur once",
        ),
        (
            &["get", "file", "-o"],
            "Missing value for option \"--output\".",
        ),
        (&["get", "file", "-dabc"], "Unknown option \"-b\"."),
        (&["-界h"], "Unknown option \"-界\"."),
        (
            &["--help", "--config", "a", "--version"],
            "Option \"--help\" cannot be combined",
        ),
    ] {
        let error = Args::parse_from(args).unwrap_err().to_string();
        assert!(error.contains(message), "{args:?} {error}");
    }
    assert_eq!(usage(&Args::parse_from(["--help", "-V"]).unwrap()), VERSION);
    assert!(usage(&Args::parse_from(["--help", "--version"]).unwrap()).contains("nsyte"));
    let deploy = Args::parse_from(["deploy", "-ivf=", "."]).unwrap();
    assert!(deploy.flag("force") && deploy.flag("verbose") && deploy.flag("non-interactive"));
    assert_eq!(
        Args::parse_from(["get", "file", "-o=", "file.txt"])
            .unwrap()
            .get("output"),
        Some("file.txt")
    );
}

#[test]
fn credentialed_endpoints_never_reach_the_terminal_or_the_network() {
    for (key, value) in [
        (
            "--servers",
            "https://safe.test,https://user:private@example.org",
        ),
        ("--relays", "wss://relay.test?access_token=private"),
    ] {
        let error = Args::parse_from(["deploy", ".", key, value])
            .unwrap_err()
            .to_string();
        assert!(error.contains("Remove credentials"));
        assert!(!error.contains("private"));
    }
    let error =
        Args::parse_from(["bunker", "connect", "--relay", "user:private@relay.test"]).unwrap_err();
    assert!(!format!("{error}").contains("private"));
}
