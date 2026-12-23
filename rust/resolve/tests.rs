use super::*;
use rustic_applesauce::helpers::{AddressPointer, ProfilePointer, naddr_encode, nprofile_encode};

pub(super) const PUBKEY: &str = "266815e0c9210dfa324c6cba3573b14bee49da4209a9456f9484e5106cd408a5";
const NPUB: &str = "npub1ye5ptcxfyyxl5vjvdjar2ua3f0hynkjzpx552mu5snj3qmx5pzjscpknpr";

#[test]
fn normalize_relay_input_and_reject_invalid_entries() {
    for (input, expected) in [
        ("relay.damus.io", "wss://relay.damus.io/"),
        ("  Relay.Damus.io/ ", "wss://relay.damus.io/"),
        ("127.0.0.1:7777", "wss://127.0.0.1:7777/"),
        ("localhost:4869", "wss://localhost:4869/"),
        ("[::1]:4869", "wss://[::1]:4869/"),
        ("ws://localhost:4869", "ws://localhost:4869/"),
        ("wss://nos.lol", "wss://nos.lol/"),
        ("https://nos.lol", "wss://nos.lol/"),
        ("http://localhost:7777", "ws://localhost:7777/"),
        ("https://EXAMPLE.com:443/x?y=z", "wss://example.com/x?y=z"),
    ] {
        assert_eq!(normalize_relay(input).unwrap(), expected);
    }
    for value in ["  not a url  ", "", "wss://", "not-a-relay://example.org"] {
        assert_eq!(
            normalize_relay(value).unwrap_err().to_string(),
            format!("Invalid relay URL: {}", value.trim())
        );
    }
    let entries = "relay.damus.io,  wss://relay.damus.io ,nos.lol, https://nos.lol, ";
    validate_relay_input(entries).unwrap();
    assert_eq!(
        parse_relays(entries),
        ["wss://relay.damus.io/", "wss://nos.lol/"]
    );
    assert_eq!(
        validate_relay_input("nos.lol, not a url")
            .unwrap_err()
            .to_string(),
        "Invalid relay URL: not a url"
    );
    assert!(parse_relays("nos.lol, not a url").is_empty());
}

#[test]
fn relay_credentials_are_rejected_before_normalization_without_echoing_input() {
    for unsafe_url in [
        "ws://user:private@relay.example",
        "user:private@relay.example:8443",
        "https://relay.example/path?access_token=private",
        "wss://bad host/?%74oken=private",
        "relay.example?X-Amz-Signature=private",
    ] {
        let input = format!("wss://public.example/, {unsafe_url}");
        assert_eq!(
            parse_relays_checked(&input).unwrap_err().to_string(),
            "Relay URLs must not contain credentials."
        );
        assert!(parse_relays(&input).is_empty());
    }
    assert_eq!(
        normalize_relay("bad host\x1b[2J?view=private#hidden")
            .unwrap_err()
            .to_string(),
        "Invalid relay URL: bad host�[2J"
    );
    assert_eq!(
        normalize_relay("wss://example.org/@name?view=profile").unwrap(),
        "wss://example.org/@name?view=profile"
    );
}

#[test]
fn priorities_preserve_project_values_and_explicit_empty_overrides() {
    let args = Args::default();
    let config = Config {
        relays: vec!["wss://cfg.example.com".into()],
        servers: vec!["https://cfg.example.com".into()],
        ..Default::default()
    };
    assert_eq!(relays(&args, &config, true), config.relays);
    assert_eq!(servers(&args, &config), config.servers);
    for empty in ["", "  ", "\n\t", ",  ,,,"] {
        let options = args.with("relays", empty).with("servers", empty);
        assert!(relays(&options, &config, false).is_empty());
        assert!(servers(&options, &config).is_empty());
    }
    let override_args = args
        .with(
            "relays",
            "relay1.example.com, ws://localhost:4869, ,relay1.example.com",
        )
        .with("servers", "\t A, b, ,A, unicode🚀 \n");
    assert_eq!(
        relays(&override_args, &config, false),
        ["wss://relay1.example.com/", "ws://localhost:4869/"]
    );
    assert_eq!(
        servers(&override_args, &config),
        ["A", "b", "A", "unicode🚀"]
    );
    let empty = Config::default();
    assert!(servers(&args, &empty).is_empty());
    assert_eq!(relays(&args, &empty, false), crate::broadcast_relays());
    let mut get = args;
    get.command = "get".into();
    assert_eq!(relays(&get, &empty, true), discovery_relays());
}

#[tokio::test]
async fn local_identifiers_derive_the_same_key_for_hex_npub_profile_and_address() {
    let profile = nprofile_encode(&ProfilePointer {
        pubkey: PUBKEY.into(),
        relays: vec!["wss://example.com".into()],
    })
    .unwrap();
    let address = naddr_encode(&AddressPointer {
        pubkey: PUBKEY.into(),
        kind: 35128,
        identifier: "named".into(),
        relays: vec![],
    })
    .unwrap();
    assert_eq!(npub(PUBKEY).unwrap(), NPUB);
    assert!(npub("bad").is_err());
    for input in [
        format!("  {PUBKEY}\t"),
        PUBKEY.to_ascii_uppercase(),
        NPUB.into(),
        profile,
        address,
    ] {
        assert_eq!(identifier(&input).await.unwrap(), PUBKEY);
    }
    assert_eq!(
        identifier("").await.unwrap_err().to_string(),
        "Invalid pubkey input: empty or not a string"
    );
    assert!(
        identifier("invalid_input")
            .await
            .unwrap_err()
            .to_string()
            .contains("Invalid pubkey format: invalid_input")
    );
    for secret in [
        "nsec1secret",
        "nbunksec1secret",
        "bunker://secret",
        "nostrconnect://secret",
        "https://user:secret@example.com/",
        "ws://localhost/?token=secret",
    ] {
        let message = identifier(secret).await.unwrap_err().to_string();
        assert!(!message.contains("secret"));
        assert!(message.contains("[redacted]"));
    }
    for (input, shown) in [
        ("https://example.com/?view=private", "https://example.com/"),
        ("not-\x1b[2J-a-key", "not-�[2J-a-key"),
    ] {
        let message = identifier(input).await.unwrap_err().to_string();
        assert!(message.starts_with(&format!("Invalid pubkey format: {shown}\n")));
    }
}

#[tokio::test]
async fn key_precedence_does_not_read_the_keychain_or_open_redundant_connections() {
    let args = Args::default();
    let config = Config {
        bunker_pubkey: Some("selected".into()),
        ..Default::default()
    };
    let invalid = args.with("sec", "not a secret");
    assert_eq!(
        pubkey(&invalid.with("pubkey", NPUB), &config)
            .await
            .unwrap(),
        PUBKEY
    );
    let error = pubkey(&invalid.with("pubkey", "oops"), &config)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with(
        "Failed to resolve pubkey from --pubkey parameter: Invalid pubkey format: oops"
    ));
    assert!(
        pubkey(&invalid, &config)
            .await
            .unwrap_err()
            .to_string()
            .starts_with("Invalid secret format in --sec.")
    );
    assert_eq!(pubkey(&args, &config).await.unwrap(), "selected");
    let key = "11".repeat(32);
    let signer = auth::from_secret(&key).await.unwrap();
    let expected = signer.pubkey().to_owned();
    assert_eq!(
        pubkey(&args.with("sec", &key), &config).await.unwrap(),
        expected
    );
    assert!(
        pubkey(&args.with("sec", "nsec1bad"), &config)
            .await
            .is_err()
    );
    let prompted = Some(("nbunksec1alreadyused".into(), Some(signer)));
    assert_eq!(
        explicit_pubkey(&args, prompted).await.unwrap(),
        Some(expected)
    );
    assert!(can_prompt(&args, true));
    assert!(!can_prompt(&args, false));
    for command in ["download", "get", "list"] {
        let mut args = Args::default().with("non-interactive", "true");
        args.command = command.into();
        let err = pubkey(&args, &Config::default()).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "No public key available. Provide --pubkey, --sec, or configure a bunker."
        );
    }
}

#[tokio::test]
async fn interactive_selection_handles_private_keys_existing_bunkers_and_cancel() {
    let key = "11".repeat(32);
    let expected = auth::from_secret(&key).await.unwrap().pubkey().to_owned();
    let private = KeyChoice::Private(Zeroizing::new(key.clone()));
    let existing = || KeyChoice::Existing("stored".into());
    let scripted = async |choice: Option<Result<KeyChoice>>, stored: Result<Option<String>>| {
        interactive_pubkey(
            choice.is_some(),
            async || choice.expect("unexpected prompt"),
            async |account: &str| {
                assert_eq!(account, "stored");
                stored
            },
        )
        .await
    };

    assert_eq!(
        scripted(Some(Ok(private)), Ok(None)).await.unwrap(),
        expected
    );
    assert_eq!(
        scripted(Some(Ok(existing())), Ok(Some(key))).await.unwrap(),
        expected
    );
    assert_eq!(
        scripted(Some(Ok(existing())), Ok(None))
            .await
            .unwrap_err()
            .to_string(),
        "Failed to obtain public key"
    );
    let invalid = KeyChoice::Private(Zeroizing::new("invalid".into()));
    assert!(scripted(Some(Ok(invalid)), Ok(None)).await.is_err());
    let err = scripted(Some(Ok(existing())), Ok(Some("broken".into())))
        .await
        .unwrap_err();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    let err = scripted(Some(Ok(KeyChoice::NewBunker)), Ok(None))
        .await
        .unwrap_err();
    assert_eq!(err.downcast_ref::<Exit>().unwrap().0, 1);
    let err = scripted(Some(Err(anyhow!("cancelled"))), Ok(None))
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "cancelled");
    let err = scripted(Some(Ok(existing())), Err(anyhow!("keychain error")))
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "keychain error");
    let err = scripted(None, Ok(None)).await.unwrap_err();
    assert!(err.to_string().starts_with("No public key available."));
}

#[tokio::test]
async fn closed_prompt_does_not_fall_back_to_the_configured_identity() {
    // A child process gives the real hidden-input prompt an isolated EOF while
    // other tests and the developer's terminal keep their own standard input.
    const CHILD: &str = "NSYTE_TEST_RESOLVER_CLOSED_PROMPT";
    if std::env::var_os(CHILD).is_none() {
        let result = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "resolve::tests::closed_prompt_does_not_fall_back_to_the_configured_identity",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{stderr}");
        assert_eq!(stderr.matches("Enter your nsec or nbunksec").count(), 3);
        return;
    }
    let args = Args::default().with("prompt-sec", "true");
    let config = Config {
        bunker_pubkey: Some(PUBKEY.into()),
        ..Default::default()
    };
    let err = pubkey(&args, &config).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Failed to read a valid secret after 3 attempts."
    );
}
