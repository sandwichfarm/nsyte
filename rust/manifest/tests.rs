use super::*;
use serde_json::{Value, json};

const KEY: &str = "266815e0c9210dfa324c6cba3573b14bee49da4209a9456f9484e5106cd408a5";
const INDEX_HASH: &str = "505fc7d533bdc46062b90d77a1db6afed2d27249994468edd9e7ee46a34bb059";

fn file(path: &str, hash: &str) -> FileEntry {
    FileEntry {
        path: path.into(),
        sha256: hash.into(),
        ..Default::default()
    }
}

fn manifest(kind: u16, tags: Value) -> Event {
    Event {
        kind,
        pubkey: KEY.into(),
        tags: serde_json::from_value(tags).unwrap(),
        content: "not part of the snapshot".into(),
        ..Default::default()
    }
}

#[test]
fn gateway_keys_match_nip5a_and_nostr_tools() {
    for (hex_key, label) in [
        ("00".repeat(32), "0".repeat(50)),
        (
            "ff".repeat(32),
            "6dp5qcb22im238nr3wvp0ic7q99w035jmy2iw7i6n43d37jtof".to_owned(),
        ),
        (
            KEY.into(),
            "0ygl461f4ecz5thkn8eksa36nepjpij86s83ti8yzokopd3ag5".into(),
        ),
    ] {
        assert_eq!(encode_pubkey_base36(&hex_key).unwrap(), label);
        assert_eq!(decode_pubkey_base36(&label).unwrap(), hex_key);
    }
    for byte in 0..=u8::MAX {
        let key = hex::encode([byte; 32]);
        let label = encode_pubkey_base36(&key).unwrap();
        assert_eq!(label.len(), 50);
        assert!(
            label
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        assert_eq!(decode_pubkey_base36(&label).unwrap(), key);
    }
    assert_eq!(
        naddr(KEY, "blog").unwrap(),
        "naddr1qvzqqqyf8qpzqfngzhsvjggdlgeycm96x4emzjlwf8dyyzdfg4hefp89zpkdgz99qqzxymr0vua78e32"
    );
}

#[test]
fn gateway_keys_require_correct_width_alphabet_and_range() {
    for bytes in [31, 33] {
        assert_eq!(
            encode_pubkey_base36(&"ab".repeat(bytes))
                .unwrap_err()
                .to_string(),
            format!("Expected 32-byte pubkey, got {bytes} bytes")
        );
    }
    assert!(encode_pubkey_base36("zz").is_err());
    assert!(naddr("zz", "blog").is_err());
    assert!(naddr(KEY, &"a".repeat(256)).is_err());
    for length in [49, 51] {
        assert_eq!(
            decode_pubkey_base36(&"0".repeat(length))
                .unwrap_err()
                .to_string(),
            format!("Expected 50-character base36 string, got {length} characters")
        );
    }
    for ch in ['A', 'Z', '!', 'é'] {
        let encoded = format!("{ch}{}", "0".repeat(49));
        assert_eq!(
            decode_pubkey_base36(&encoded).unwrap_err().to_string(),
            format!("Invalid base36 character: '{ch}'")
        );
    }
    for overflow in [
        "z".repeat(50),
        "6dp5qcb22im238nr3wvp0ic7q99w035jmy2iw7i6n43d37jtog".into(),
    ] {
        assert_eq!(
            decode_pubkey_base36(&overflow).unwrap_err().to_string(),
            "Base36 value does not fit into 32-byte pubkey"
        );
    }
}

#[test]
fn identifiers_enforce_the_dns_label_limit_and_offer_corrections() {
    for id in [
        "blog",
        "my-site",
        "a",
        "1",
        "123",
        "a-b-c",
        "--ok",
        "1234567890123",
    ] {
        validate_id(id).unwrap();
    }
    for (id, message) in [
        ("", "Site identifier cannot be empty"),
        (
            "---",
            "Site identifier cannot end with a hyphen. Try \"site\"",
        ),
        (
            "blog--",
            "Site identifier cannot end with a hyphen. Try \"blog\"",
        ),
        (
            "UPPER-",
            "Site identifier cannot end with a hyphen. Try \"UPPER\"",
        ),
        (
            "12345678901234",
            "Site identifier \"12345678901234\" is too long (14 chars, max 13). Try \"1234567890123\"",
        ),
        (
            "123456789012😀",
            "Site identifier \"123456789012😀\" is too long (14 chars, max 13). Try \"123456789012\"",
        ),
        (
            "My_site",
            "Invalid site identifier \"My_site\". Try \"my-site\" (lowercase, no underscores, max 13 chars)",
        ),
    ] {
        assert_eq!(validate_id(id).unwrap_err().to_string(), message);
    }
    for (input, suggestion) in [
        ("HELLO", "hello"),
        ("my_blog", "my-blog"),
        ("my.blog!", "myblog"),
        ("my site", "mysite"),
        ("my@site!", "mysite"),
        ("abcdefghijkl-nop", "abcdefghijkl"),
        ("My_Cool_Blog_123", "my-cool-blog"),
        ("!!!", "site"),
        ("---", "site"),
        ("", "site"),
    ] {
        assert!(validate_id(input).is_err());
        assert_eq!(suggest_id(input), suggestion);
        validate_id(suggestion).unwrap();
    }
}

#[test]
fn site_template_preserves_file_order_and_only_adds_missing_leading_slashes() {
    let files = [file("index.html", "abc"), file("//img.png", "def")];
    let cfg = Config {
        id: Some("blog".into()),
        servers: vec!["https://a.example".into(), "https://b.example".into()],
        relays: vec!["wss://r.example".into()],
        title: Some("   ".into()),
        description: Some("My Site".into()),
        source: Some("https://example.com/repo".into()),
        ..Default::default()
    };
    assert_eq!(
        json!(site(&files, &cfg, 0)),
        json!({
            "kind":35128, "created_at":0, "content":"",
            "tags":[
                ["d","blog"], ["path","/index.html","abc"], ["path","//img.png","def"],
                ["server","https://a.example"], ["server","https://b.example"],
                ["relay","wss://r.example"], ["title","   "], ["description","My Site"],
                ["source","https://example.com/repo"], ["client","nsyte"]
            ]
        })
    );
}

#[test]
fn root_omits_empty_metadata_and_keeps_nonempty_values_independent() {
    let cfg = Config {
        id: Some(String::new()),
        title: Some(String::new()),
        description: Some(String::new()),
        source: Some(String::new()),
        ..Default::default()
    };
    let expected = site(&[], &Config::default(), 10);
    assert_eq!(site(&[], &cfg, 10), expected);
    assert_eq!(expected.kind, ROOT_KIND);
    assert_eq!(json!(expected.tags), json!([["client", "nsyte"]]));
    for (name, value) in [
        ("title", "Title"),
        ("description", "  "),
        ("source", "https://repo"),
    ] {
        let cfg = serde_json::from_value(json!({(name):value})).unwrap();
        assert_eq!(
            json!(site(&[], &cfg, 1).tags),
            json!([[name, value], ["client", "nsyte"]])
        );
    }
}

#[test]
fn server_tags_are_read_as_ordered_blossom_roots() {
    let event = manifest(
        ROOT_KIND,
        json!([
            [],
            ["server"],
            ["server", "invalid"],
            ["server", "https://A.example:443/a?b=1#c"],
            ["relay", "wss://relay.example"],
            ["server", "http://localhost:9000/blob"],
            ["server", "https://a.example"],
            ["server", "data:text/plain,x"]
        ]),
    );
    assert_eq!(
        servers(&event),
        [
            "https://a.example/",
            "http://localhost:9000/",
            "https://a.example/"
        ]
    );
}

#[test]
fn fallback_must_match_an_exact_scanned_path() {
    let files = [file("/index.html", "idx"), file("/fallback.html", "fb")];
    for missing in [
        None,
        Some(""),
        Some("missing.html"),
        Some("/Fallback.html"),
        Some("//fallback.html"),
    ] {
        assert_eq!(fallback_file(&files, missing), None);
        assert_eq!(mappings(&files, &[], missing), files);
    }
    for fallback in [Some("/fallback.html"), Some("fallback.html")] {
        assert_eq!(fallback_file(&files, fallback), Some(&files[1]));
        let mapped = mappings(&files, &[], fallback);
        assert_eq!(&mapped[..2], &files);
        assert_eq!(mapped[2], file("/404.html", "fb"));
    }
    let empty = [file("/fallback.html", "")];
    assert_eq!(mappings(&empty, &[], Some("fallback.html")), empty);
}

#[test]
fn successful_uploads_win_but_scanned_files_fill_the_gaps() {
    let files = [
        file("/index.html", "old"),
        file("/style.css", "css"),
        file("///STYLE.css", "ignored"),
        file("/404.html", "old404"),
        file("/other", "other"),
    ];
    let uploaded = [
        file("///INDEX.HTML", "upload"),
        file("/script.js", "js"),
        file("/script.js", "newjs"),
    ];
    assert_eq!(
        mappings(&files, &uploaded, Some("index.html")),
        [
            file("///INDEX.HTML", "upload"),
            file("/script.js", "newjs"),
            file("/style.css", "css"),
            file("/404.html", "upload"),
            file("/other", "other")
        ]
    );
}

#[test]
fn mappings_preserve_distinct_upload_spellings_and_first_fallback_upload() {
    let files = [file("/a", "local"), file("a", "relative")];
    let uploaded = [
        file("/a", "first"),
        file("/A", "second"),
        file("/a", "last"),
    ];
    assert_eq!(
        mappings(&files, &uploaded, Some("a")),
        [
            file("/a", "last"),
            file("/A", "second"),
            file("a", "relative"),
            file("/404.html", "first")
        ]
    );
}

#[test]
fn addresses_distinguish_root_named_and_non_site_events() {
    assert_eq!(
        address(&manifest(ROOT_KIND, json!([["d", "ignored"]]))).unwrap(),
        format!("15128:{KEY}:")
    );
    assert_eq!(
        address(&manifest(NAMED_KIND, json!([["d", "blog"]]))).unwrap(),
        format!("35128:{KEY}:blog")
    );
    for tags in [json!([]), json!([["d"]]), json!([["d", ""]])] {
        let event = manifest(NAMED_KIND, tags);
        assert_eq!(
            address(&event).unwrap_err().to_string(),
            "Named site manifest is missing d tag"
        );
        assert!(snapshot(&event, None, None, 0).is_err());
    }
    let other = manifest(1, json!([]));
    assert_eq!(
        address(&other).unwrap_err().to_string(),
        "Unsupported manifest kind for site address: 1"
    );
    assert_eq!(
        snapshot(&other, None, None, 0).unwrap_err().to_string(),
        "Snapshots can only be created from root or named site manifests"
    );
}

#[test]
fn aggregate_matches_javascript_sorting_duplicates_and_raw_paths() {
    let mut event = manifest(
        ROOT_KIND,
        json!([
            ["path", "/b.html", "b".repeat(64)],
            ["title", "Ignored"],
            ["x", "other", "ignored"],
            ["path", "/a.html", "a".repeat(64), "extra"]
        ]),
    );
    let expected = "3f5ef03829d4b9d818cf6ac6bf97af6b6559d94822e1b64baf13c4cf9d3f7639";
    assert_eq!(aggregate(&event).unwrap(), expected);
    event.tags.reverse();
    assert_eq!(aggregate(&event).unwrap(), expected);

    let unicode = manifest(
        ROOT_KIND,
        json!([
            ["path", "/\u{e000}", "x"],
            ["path", "/😀", "x"],
            ["path", "/😀", "x"],
            ["path", "foo", "a"]
        ]),
    );
    assert_eq!(
        aggregate(&unicode).unwrap(),
        "abc9c18b30afd22fd706812d86708fdd2c82c65d1f0cb0c86e287871d2c648b0"
    );
}

#[test]
fn aggregate_uses_exactly_one_nonempty_existing_hash() {
    let event = manifest(
        ROOT_KIND,
        json!([
            ["x", "ignored"],
            ["path"],
            ["x", "author-hash", "aggregate", "ignored"]
        ]),
    );
    assert_eq!(aggregate(&event).unwrap(), "author-hash");
    for (tags, message) in [
        (
            json!([["x", "a", "aggregate"], ["x", "b", "aggregate"]]),
            "Manifest contains multiple aggregate x tags",
        ),
        (
            json!([["x", "", "aggregate"]]),
            "Manifest aggregate x tag is missing a hash value",
        ),
        (
            json!([[], ["x", "other"]]),
            "Manifest must include at least one path tag",
        ),
        (json!([["path"]]), "Manifest contains an invalid path tag"),
        (
            json!([["path", "", "hash"]]),
            "Manifest contains an invalid path tag",
        ),
        (
            json!([["path", "/a", ""]]),
            "Manifest contains an invalid path tag",
        ),
    ] {
        let event = manifest(ROOT_KIND, tags);
        assert_eq!(aggregate(&event).unwrap_err().to_string(), message);
        assert_eq!(
            snapshot(&event, None, None, 1).unwrap_err().to_string(),
            message
        );
    }
}

#[test]
fn snapshot_copies_only_approved_tags_and_first_lineage_origin() {
    let event = manifest(
        NAMED_KIND,
        json!([
            [],
            ["d", "blog"],
            ["a", "parent"],
            ["path", "/index.html", "abc"],
            ["A", "origin", "wss://hint"],
            ["A", "ignore"],
            ["title", "My Blog"],
            ["path", "/post.html", "def", "extra"],
            ["description", "description"],
            ["source", "https://example.com/repo"],
            ["server", "https://cdn.example.com"],
            ["relay", "wss://relay.example.com"],
            ["app", "31990:key:blog-app", "wss://relay.example.com"],
            ["client", "other"],
            ["x", "existing", "aggregate", "extra"],
            ["p", "other"]
        ]),
    );
    let snapshot = snapshot(&event, None, None, 123).unwrap();
    assert_eq!(
        json!(snapshot),
        json!({
            "kind":5128,"created_at":123,"content":"",
            "tags":[
                ["a",format!("35128:{KEY}:blog")], ["A","origin","wss://hint"],
                ["path","/index.html","abc"], ["title","My Blog"],
                ["path","/post.html","def","extra"], ["description","description"],
                ["source","https://example.com/repo"], ["server","https://cdn.example.com"],
                ["relay","wss://relay.example.com"], ["app","31990:key:blog-app","wss://relay.example.com"],
                ["x","existing","aggregate"], ["client","nsyte"]
            ]
        })
    );
}

#[test]
fn snapshot_descriptive_overrides_replace_in_place_drop_or_append() {
    let event = manifest(
        ROOT_KIND,
        json!([
            ["title", "first"],
            ["path", "/index.html", "a".repeat(64)],
            ["title", "second"],
            ["description", "original"],
            ["description", "other"]
        ]),
    );
    let unchanged = snapshot(&event, None, None, 1).unwrap();
    assert_eq!(unchanged.tags[1..6], event.tags);
    let custom = snapshot(&event, Some("release"), Some("notes"), 1).unwrap();
    assert_eq!(
        json!(custom.tags),
        json!([
            ["a", format!("15128:{KEY}:")],
            ["title", "release"],
            ["path", "/index.html", "a".repeat(64)],
            ["description", "notes"],
            ["x", INDEX_HASH, "aggregate"],
            ["client", "nsyte"]
        ])
    );
    let dropped = snapshot(&event, Some(""), Some(""), 1).unwrap();
    assert_eq!(
        json!(dropped.tags),
        json!([
            ["a", format!("15128:{KEY}:")],
            ["path", "/index.html", "a".repeat(64)],
            ["x", INDEX_HASH, "aggregate"],
            ["client", "nsyte"]
        ])
    );
    let bare = manifest(ROOT_KIND, json!([["path", "/index.html", "a".repeat(64)]]));
    assert_eq!(snapshot(&bare, Some(""), None, 1).unwrap(), dropped);
    let appended = snapshot(&bare, Some("Title"), Some("Description"), 1).unwrap();
    assert_eq!(
        json!(appended.tags[2..4]),
        json!([["title", "Title"], ["description", "Description"]])
    );
}
