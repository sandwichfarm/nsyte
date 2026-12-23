use super::*;
use serde_json::json;
use tempfile::tempdir;

fn paths(issues: &[Issue]) -> Vec<&str> {
    issues.iter().map(|issue| issue.path.as_str()).collect()
}

#[test]
fn canonical_schema_required_fields_and_root_identifiers() {
    assert_eq!(
        SCHEMA["$id"],
        "https://nsyte.run/schemas/config.schema.json"
    );
    for config in [
        json!({"relays":[], "servers":[]}),
        SCHEMA["examples"][0].clone(),
        SCHEMA["examples"][1].clone(),
        SCHEMA["examples"][3].clone(),
    ] {
        assert_eq!(validate(&config), []);
    }
    for id in [
        Value::Null,
        json!(""),
        json!("-blog"),
        json!("a123456789012"),
    ] {
        assert!(validate(&json!({"id":id,"relays":[],"servers":[]})).is_empty());
    }
    for id in [
        json!("end-"),
        json!("UPPER"),
        json!("a_b"),
        json!("12345678901234"),
        json!(1),
    ] {
        let errors = validate(&json!({"id":id,"relays":[],"servers":[]}));
        assert_eq!(
            errors.last().unwrap().message,
            "must match exactly one schema in oneOf"
        );
        assert!(errors.iter().all(|e| e.path == "/id"));
        // The empty-string enum in the id schema is unrelated to app platforms.
        assert!(suggestions(&errors).is_empty());
    }
    let errors = validate(&json!({"unknown":true, "other": 1}));
    assert_eq!(paths(&errors), ["/", "/", "/", "/"]);
    assert_eq!(errors[0].message, "must have required property 'relays'");
    assert_eq!(errors[1].message, "must have required property 'servers'");
    assert_eq!(errors[2].message, "must NOT have additional properties");
    assert_eq!(
        suggestions(&errors),
        [
            "Add at least one relay URL to the 'relays' array",
            "Add at least one Blossom server URL to the 'servers' array"
        ]
    );
    assert_eq!(validate(&Value::Null)[0].message, "must be object");
}

#[test]
fn schema_reports_every_error_in_ajv_order_and_deduplicates_suggestions() {
    let bad = json!({
        "servers":["ftp://server"],
        "relays":["bad","bad","bad","ws://localhost:3000",5],
        "bunkerPubkey":"invalid-hex",
        "appHandler":{"enabled":true}
    });
    let errors = validate(&bad);
    assert_eq!(
        paths(&errors),
        [
            "/bunkerPubkey",
            "/relays/0",
            "/relays/0",
            "/relays/1",
            "/relays/1",
            "/relays/2",
            "/relays/2",
            "/relays/4",
            "/relays",
            "/servers/0",
            "/appHandler",
            "/appHandler"
        ]
    );
    assert_eq!(errors[1].message, "must match pattern \"^wss?://\"");
    assert_eq!(errors[2].message, "must match format \"uri\"");
    assert_eq!(
        errors[8].message,
        "must NOT have duplicate items (items ## 2 and 1 are identical)"
    );
    assert_eq!(errors[10].message, "must have required property 'kinds'");
    assert_eq!(
        suggestions(&errors),
        [
            "Bunker public key must be a 64-character hex string",
            "Relay URLs must start with 'wss://' or 'ws://'",
            "Server URLs must start with 'https://' or 'http://'",
        ]
    );
    assert_eq!(
        validate(&json!({"relays":"ws://host","servers":null,"publishRelayList":2})).len(),
        3
    );
}

#[test]
fn web_patterns_platforms_kinds_and_profiles() {
    let mut config = json!({
        "relays":["wss://localhost","ws://[::1]:4000/path"],
        "servers":["https://example.org","http://127.0.0.1:8000"],
        "source":"https://git.example/nsyte",
        "gatewayHostnames":["localhost","a.b.","My-Site.ORG"],
        "id":null,"publishProfile":true, "publishAppHandler":true,
        "appHandler":{"id":"a-b_1","kinds":[0,1,30023,65535],
            "name":"Name","icon":"https://example.org/picture",
            "platforms":{"web":{"patterns":[{"url":"https://example.org/e/<bech32>",
                "entities":["npub","naddr","nevent","nprofile","note"]}]},"linux":"x"}},
        "profile":{"display_name":"n","name":"n","about":"a","nip05":"user@org","lud16":"user@org",
            "website":"https://example.org", "banner":"ipfs:cid", "picture":"https://example.org/p"}
    });
    assert!(validate(&config).is_empty());
    config["appHandler"]["kinds"] = json!([1, 1.0, 65536, -1, -1.2, "1"]);
    config["appHandler"]["platforms"]["web"]["patterns"] =
        json!([{},{"url":"wrong","entities":["nsec"]}]);
    config["profile"]["nip05"] = json!("broken");
    config["profile"]["lud16"] = json!("a@@b");
    config["profile"]["extra"] = json!(0);
    config["gatewayHostnames"] =
        json!(["a.", "a..", "a-b-", "-a", "http://bad", "é", "a".repeat(64)]);
    config["source"] = json!("ssh://user@org/repo");
    let errors = validate(&config);
    assert_eq!(
        paths(&errors),
        [
            "/profile",
            "/profile/nip05",
            "/profile/lud16",
            "/gatewayHostnames/1",
            "/gatewayHostnames/2",
            "/gatewayHostnames/3",
            "/gatewayHostnames/4",
            "/gatewayHostnames/5",
            "/gatewayHostnames/6",
            "/source",
            "/appHandler/kinds/2",
            "/appHandler/kinds/3",
            "/appHandler/kinds/4",
            "/appHandler/kinds/4",
            "/appHandler/kinds/5",
            "/appHandler/kinds",
            "/appHandler/platforms/web/patterns/0",
            "/appHandler/platforms/web/patterns/1/url",
            "/appHandler/platforms/web/patterns/1/entities/0"
        ]
    );
    assert_eq!(
        suggestions(&errors),
        [
            "Event kinds must be between 0 and 65535",
            "Valid platforms are: web, linux, windows, macos, android, ios",
        ]
    );
}

#[test]
fn uri_and_hostname_formats_follow_schema_semantics() {
    for uri in [
        "https://",
        "https:/",
        "https://x:bad",
        "nsite:abc",
        "https://[::1]:100000",
        "https://a/%3a",
        "https://user:name@host",
        "http://localhost:3000",
    ] {
        let config = json!({"relays":[],"servers":[],"$schema":uri});
        assert!(validate(&config).is_empty(), "{uri}");
    }
    for uri in [
        "bad",
        "https:",
        "https:?x=y",
        "http:#a",
        "https://x#bad#x",
        "https://é",
        "http://a/%g0",
        "https://a b",
    ] {
        let config = json!({"relays":[],"servers":[],"$schema":uri});
        assert_eq!(
            validate(&config)[0].message,
            "must match format \"uri\"",
            "{uri}"
        );
    }
    let label = "x".repeat(63);
    let valid = format!("{label}.{label}.{label}.{}.", "x".repeat(61));
    let invalid = format!("{label}.{label}.{label}.{label}");
    assert_eq!(
        paths(&validate(
            &json!({"relays":[],"servers":[],"gatewayHostnames":[valid,invalid]})
        )),
        ["/gatewayHostnames/1"]
    );
}

#[test]
fn custom_site_publication_rules() {
    // A missing handler is allowed. A blank or mistyped handler should only
    // report its own type error, without a second error for a nested id.
    for handler in [json!(""), json!(0), json!(false), Value::Null] {
        let config = json!({
            "relays": [], "servers": [], "publishAppHandler": true, "appHandler": handler
        });
        let issues = validate(&config);
        assert_eq!(paths(&issues), ["/appHandler"]);
        assert_eq!(issues[0].message, "must be object");
    }
    let mut root =
        json!({"relays":[],"servers":[],"publishAppHandler":true,"appHandler":{"kinds":[]}});
    for id in [Value::Null, json!("")] {
        root["id"] = id;
        assert_eq!(paths(&validate(&root)), ["/appHandler/id"]);
    }
    root["appHandler"]["id"] = json!("handler");
    assert!(validate(&root).is_empty());
    root["id"] = json!("named");
    root["appHandler"].as_object_mut().unwrap().remove("id");
    assert!(validate(&root).is_empty());
    for name in ["publishProfile", "publishRelayList", "publishServerList"] {
        root[name] = true.into();
    }
    let errors = validate(&root);
    assert_eq!(paths(&errors), ["/publishProfile", "/profile"]);
    assert!(
        errors[0]
            .message
            .contains("Remove publishProfile, publishRelayList, publishServerList")
    );
    root["id"] = Value::Null;
    root["appHandler"]["id"] = json!("h");
    for empty in [json!({}), json!([]), json!(""), Value::Null] {
        root["profile"] = empty;
        assert!(
            validate(&root)
                .last()
                .unwrap()
                .message
                .starts_with("is required when")
        );
    }
    root["profile"] = json!({"name":"N"});
    assert!(validate(&root).is_empty());
}

#[test]
fn custom_path_round_trip_and_backup() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("apps/site/config.json");
    let args = Args::default().with("config", file.to_string_lossy());
    assert_eq!(path(&Args::default()), Path::new(DEFAULT_PATH));
    assert_eq!(
        command_path(&args, "file")?,
        std::env::current_dir()?.join(DEFAULT_PATH)
    );
    assert_eq!(path(&args), file);
    assert_eq!(load(&args)?.gateway_hostnames, ["nsite.lol"]);
    assert!(read(&file)?.is_none());
    let mut config = Config {
        schema: Some(SCHEMA["$id"].as_str().unwrap().to_owned()),
        id: Some("example".to_owned()),
        title: Some("Before".to_owned()),
        description: Some("Demo".to_owned()),
        relays: vec!["wss://relay".into()],
        servers: vec!["https://blossom".into()],
        ..Config::default()
    };
    save(&file, &config)?;
    let first = fs::read_to_string(&file)?;
    assert!(first.starts_with("{\n  \"$schema\":"));
    assert!(!first.contains("bunkerPubkey"));
    assert_eq!(load(&args)?, config);
    config.title = Some("After".to_owned());
    save(&file, &config)?;
    assert_eq!(read(&file)?.unwrap(), config);
    let backup = with_suffix(&file, ".backup");
    assert_eq!(fs::read_to_string(&backup)?, first);

    // Switching to a root site removes the id from the saved project.
    // The previous site name stays available in the backup.
    config.id = None;
    save(&file, &config)?;
    let saved: Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert!(saved.get("id").is_none());
    assert_eq!(read(&backup)?.unwrap().id.as_deref(), Some("example"));
    assert_eq!(read(&file)?, Some(config));
    assert!(save(&dir.path().join("config.yaml"), &Config::default()).is_err());
    Ok(())
}

#[test]
fn do_not_persist_a_bunker_token() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let key = "a".repeat(64);
    let mut input = Config {
        bunker_pubkey: Some(format!(
            "bunker://{key}?secret=private&relay=wss://example.test"
        )),
        ..Config::default()
    };
    save(&file, &input)?;
    assert_eq!(read(&file)?.unwrap().bunker_pubkey, Some(key));
    assert!(!fs::read_to_string(&file)?.contains("secret"));
    for key in [
        "not-a-hex-key",
        "bunker:///",
        "bunker://short?secret=something",
    ] {
        input.bunker_pubkey = Some(key.into());
        assert!(save(&file, &input).is_err());
    }
    Ok(())
}

#[test]
fn invalid_config_and_nonexistent_file_are_distinct() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let args = Args::default().with("config", file.to_string_lossy());
    fs::write(&file, "{")?;
    assert_eq!(load(&args).unwrap_err().to_string(), INVALID_JSON);
    assert!(load(&args.with("no-config", "true"))?.relays.is_empty());
    fs::write(&file, r#"{"title":"Partial"}"#)?;
    assert_eq!(read(&file).unwrap_err().to_string(), INVALID_CONFIG);
    assert_eq!(
        read_unvalidated(&file)?.unwrap().title.as_deref(),
        Some("Partial")
    );
    for partial in [
        json!({"relays":["wss://user@host"]}),
        json!({"servers":["https://host/?token=demo"]}),
    ] {
        fs::write(&file, partial.to_string())?;
        let err = read_unvalidated(&file).unwrap_err();
        assert_eq!(err.to_string(), validation::CREDENTIALS_ERROR);
    }
    assert!(read(dir.path()).is_err());
    Ok(())
}

#[test]
fn cleanup_is_idempotent_and_never_clobbers_backups() -> Result<()> {
    let dir = tempdir()?;
    let folder = dir.path().join(".nsite");
    assert!(cleanup(&folder)?);
    fs::create_dir(&folder)?;
    for name in [
        "config.json",
        "config.json.backup",
        "settings.yml",
        "config.yaml",
        "config.yml",
        "config.txt",
    ] {
        fs::write(folder.join(name), name)?;
    }
    fs::create_dir(folder.join("config-folder"))?;
    assert!(cleanup(&folder)?);
    assert!(cleanup(&folder)?);
    for name in ["config.json", "config.json.backup", "settings.yml"] {
        assert_eq!(fs::read_to_string(folder.join(name))?, name);
    }
    for name in ["config.yaml", "config.yml", "config.txt"] {
        assert!(!folder.join(name).exists());
        assert_eq!(
            fs::read_to_string(folder.join(format!("{name}.invalid-backup")))?,
            name
        );
    }
    fs::write(folder.join("config.yaml"), "second")?;
    assert!(!cleanup(&folder)?);
    assert_eq!(fs::read_to_string(folder.join("config.yaml"))?, "second");
    assert_eq!(
        fs::read_to_string(folder.join("config.yaml.invalid-backup"))?,
        "config.yaml"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn cleanup_does_not_follow_symlinks() -> Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempdir()?;
    let folder = dir.path().join(".nsite");
    let other = dir.path().join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("config.yml"), "preserve")?;
    symlink(&other, &folder)?;
    assert!(cleanup(&folder)?);
    assert_eq!(fs::read_to_string(other.join("config.yml"))?, "preserve");
    fs::remove_file(folder.clone())?;
    fs::create_dir(&folder)?;
    symlink(other.join("config.yml"), folder.join("config.yaml"))?;
    assert!(cleanup(&folder)?);
    assert!(folder.join("config.yaml").is_symlink());
    Ok(())
}

#[tokio::test]
async fn validation_command_all_exit_paths() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("local.json");
    let args = Args::parse_from(["val", "-f", file.to_str().unwrap()])?;
    assert_eq!(args.command, "validate");
    run(&args.with("schema", "true")).await?;
    assert!(run(&args).await.is_err());
    assert!(
        run(&args.with("file", dir.path().to_string_lossy()))
            .await
            .is_err()
    );
    for bad in ["{", "{}", r#"{"relays":"x","servers":[]}"#] {
        fs::write(&file, bad)?;
        let error = run(&args).await.unwrap_err();
        assert_eq!(error.downcast_ref::<Exit>().unwrap().0, 1);
    }
    for good in [
        json!({"relays":[],"servers":[]}),
        json!({"relays":[],"servers":[],"publishAppHandler":true}),
        json!({"relays":["ws://local"],"servers":[],
        "title":"Title","description":"About","publishAppHandler":true,"appHandler":{"id":"app","kinds":[1,2]}}),
    ] {
        fs::write(&file, good.to_string())?;
        run(&args).await?;
    }
    Ok(())
}

#[test]
fn updating_bunker_retains_order_and_explicit_defaults() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let mut expected = json!({
        "$schema":SCHEMA["$id"], "id":null, "title":"Site",
        "gatewayHostnames":[], "publishAppHandler":false, "publishRelayList":false,
        "publishProfile":false, "publishServerList":false, "servers":[], "relays":[]
    });
    let original = expected.to_string();
    fs::write(&file, &original)?;
    let mut config = read(&file)?.unwrap();
    config.bunker_pubkey = Some("aa".repeat(32));
    expected["bunkerPubkey"] = json!(config.bunker_pubkey);
    save(&file, &config)?;
    assert_eq!(
        fs::read_to_string(&file)?,
        serde_json::to_string_pretty(&expected)?
    );
    config.bunker_pubkey = None;
    save(&file, &config)?;
    let current: Value = serde_json::from_str(&fs::read_to_string(&file)?)?;
    assert_eq!(current.to_string(), original);
    fs::write(&file, "{")?;
    save(&file, &Config::default())?;
    assert_eq!(read(&file)?, Some(Config::default()));
    Ok(())
}

#[test]
fn deployment_gateway_defaults_only_apply_to_absent_properties() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    assert!(read_with_gateway_default(&file)?.is_none());
    let mut doc = json!({"relays":[],"servers":[]});
    fs::write(&file, doc.to_string())?;
    assert_eq!(
        read_with_gateway_default(&file)?.unwrap().gateway_hostnames,
        ["nsite.lol"]
    );
    assert!(read(&file)?.unwrap().gateway_hostnames.is_empty());
    for gateways in [json!([]), json!(["example.org"])] {
        doc["gatewayHostnames"] = gateways.clone();
        fs::write(&file, doc.to_string())?;
        let config = read_with_gateway_default(&file)?.unwrap();
        assert_eq!(json!(config.gateway_hostnames), gateways);
        assert_eq!(read(&file)?, Some(config));
    }
    Ok(())
}

#[test]
fn public_url_guard_recognizes_credentials_without_exposing_them() {
    for unsafe_url in [
        "ws://user@host",
        "https://:password@host",
        "https://:@host/?api_key=demo",
        "user:password@host:8181",
        "https://host/path?access_token=demo",
        "https://host?api%5Fkey=demo",
        "https://host/p?view=1&X-Amz-Signature=demo#part",
        "https://host/p?X-Goog-Signature=demo",
        "example.org?Sig=demo",
        "https://host?q=x&Authorization=demo",
    ] {
        assert!(has_url_credentials(unsafe_url));
    }
    for safe in [
        "wss://host:8181",
        "wss://@host",
        "https://:@host",
        "localhost:8080",
        "wss://host/path/@user",
        "https://example.org?view=grid&url=<bech32>",
        "https://host?token=",
        "ws://[::1]:8080?email=a@b",
        "https://host/path#?secret=fragment",
    ] {
        assert!(!has_url_credentials(safe));
    }
    let source = json!({
        "servers":["https://demo@host"],"relays":["wss://host/?token=demo"],
        "source":"https://host/?secret=demo","profile":{"website":"https://demo@host"},
        "appHandler":{"kinds":[1],"icon":"https://host/?sig=demo",
            "platforms":{"web":{"patterns":[{"url":"https://demo@host/e/<bech32>"}]},
            "ios":"app://host?password=demo"}}
    });
    let issues = validate(&source);
    assert_eq!(
        paths(&issues),
        [
            "/relays/0",
            "/servers/0",
            "/profile/website",
            "/source",
            "/appHandler/icon",
            "/appHandler/platforms/web/patterns/0/url",
            "/appHandler/platforms/ios"
        ]
    );
    assert!(
        issues
            .iter()
            .all(|i| i.message == validation::CREDENTIALS_ERROR)
    );
    assert!(!format!("{issues:?}").contains("demo"));
}

#[cfg(unix)]
#[test]
fn save_preserves_project_link_and_permissions_without_following_backup_links() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempdir()?;
    let target = dir.path().join("shared.json");
    let project = dir.path().join("config.json");
    let backup = dir.path().join("config.json.backup");
    let unrelated = dir.path().join("unrelated");
    let original = r#"{"relays":[],"servers":[]}"#;
    fs::write(&target, original)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640))?;
    fs::write(&unrelated, "unrelated")?;
    symlink("shared.json", &project)?;
    symlink(&unrelated, &backup)?;
    let config = Config {
        title: Some("Change".into()),
        ..Config::default()
    };
    save(&project, &config)?;
    assert!(project.is_symlink());
    assert_eq!(read(&target)?, Some(config.clone()));
    assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o777, 0o640);
    assert_eq!(fs::read_to_string(&unrelated)?, "unrelated");
    assert!(!backup.is_symlink());
    assert_eq!(fs::read_to_string(&backup)?, original);
    assert_eq!(fs::metadata(&backup)?.permissions().mode() & 0o077, 0);
    fs::remove_file(&target)?;
    assert!(save(&project, &config).is_err());
    assert!(project.is_symlink());
    Ok(())
}
