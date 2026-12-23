use super::*;

#[tokio::test]
async fn put_preserves_other_tags_and_get_streams_exact_bytes_or_writes_a_file() {
    let p = Project::new().await;
    let original = p.seed_site(Some("docs"));
    // Text-mode I/O on Windows can translate line endings or stop at Ctrl+Z.
    let data = b"\x00\xfeupdated\r\n\x1abinary\n\xff";
    p.write("src/picture.bin", data);
    let args = [
        "put",
        "src/picture.bin",
        "assets//",
        "-n",
        "docs",
        "--sec",
        SEC,
        "--created-at",
        "1700000001",
    ];
    let mut preview = args.to_vec();
    preview.extend([
        "--dry-run",
        "--dry-run-output",
        "preview",
        "--dry-run-show-kinds",
        "35128",
    ]);
    let dry_run = p.ok(&preview).await;
    contains(
        &dry_run,
        &[
            "Updated Site Manifest",
            "Files to transfer: 1",
            "Dry run only: file was not uploaded",
        ],
    );
    let template = p.preview("preview/put-manifest-35128.json");
    assert_eq!(template["pubkey"], pubkey());
    assert!(p.server.state.lock().unwrap().requests.is_empty());
    assert!(p.published().is_empty());

    let output = p.ok(&args).await;
    let event = p.last_event(35128);
    contains(
        &output,
        &[
            "Updated named site \"docs\": /assets/picture.bin",
            "Uploaded from: src/picture.bin",
            &format!("Blob: {}", hash(data)),
            &format!("Manifest: {}", event["id"].as_str().unwrap()),
            &format!("Servers: {}", p.server.url),
            &format!("Relays: {}", p.relay.url),
        ],
    );
    assert_eq!(event["created_at"], CREATED + 1);
    assert_eq!(event["tags"], template["tags"]);
    assert_eq!(event["content"], original["content"]);
    for name in ["d", "relay", "server", "title", "description", "client"] {
        assert_eq!(tags(&event, name), tags(&original, name));
    }
    assert_eq!(
        tags(&event, "path"),
        [
            json!(["path", "/index.html", hash(PAGE)]),
            json!(["path", "/assets/picture.bin", hash(data)]),
        ]
    );
    assert_eq!(p.server.calls(Method::PUT), [hash(data)]);

    let owner = pubkey();
    let get = ["get", r"assets\picture.bin", "-d", "docs", "-p", &owner];
    assert_eq!(p.run(&get, 0).await.stdout, data);
    let mut save = get.to_vec();
    save.extend(["--output", "copies/subfolder/saved.bin"]);
    let result = p.ok(&save).await;
    contains(
        &result,
        &[
            "Downloaded /assets/picture.bin to copies/subfolder/saved.bin",
            "Site owner:",
        ],
    );
    assert_eq!(p.read("copies/subfolder/saved.bin"), data);
}

#[tokio::test]
async fn get_retries_missing_and_corrupt_blobs_and_put_uses_the_user_server_list() {
    let p = Project::new().await;
    let corrupt = Blossom::start().await;
    let user = Blossom::start().await;
    let id = user.seed(ASSET);
    corrupt
        .state
        .lock()
        .unwrap()
        .blobs
        .insert(id.clone(), b"wrong bytes".to_vec());
    p.relay
        .seed(sign(10063, CREATED, json!([["server", user.url]]), ""));
    p.relay.seed(sign(
        15128,
        CREATED,
        json!([
            ["path", "/logo.bin", ""],
            ["path", "//logo.bin", id],
            ["server", corrupt.url]
        ]),
        "",
    ));
    let output = p.run(&["get", "/logo.bin", "-p", &pubkey()], 0).await;
    assert_eq!(output.stdout, ASSET);
    for server in [&p.server, &corrupt, &user] {
        assert_eq!(server.calls(Method::GET), std::slice::from_ref(&id));
    }

    p.write("home.html", PAGE);
    p.relay.seed(sign(
        15128,
        CREATED + 1,
        json!([["path", "/logo.bin", id]]),
        "",
    ));
    p.ok(&["put", "home.html", "/index.html", "--sec", SEC])
        .await;
    assert!(p.server.calls(Method::PUT).is_empty());
    assert_eq!(user.calls(Method::PUT), [hash(PAGE)]);
    assert_eq!(tags(&p.last_event(15128), "path").len(), 2);
}

#[tokio::test]
async fn get_rejects_malformed_missing_unavailable_and_corrupt_entries() {
    let p = Project::new().await;
    let id = hash(PAGE);
    p.server
        .state
        .lock()
        .unwrap()
        .blobs
        .insert(id.clone(), b"bad".to_vec());
    p.relay.seed(sign(
        15128,
        CREATED,
        json!([
            ["path", "/broken"],
            ["path", "/wrong", id],
            ["path", "/missing", hash(ASSET)]
        ]),
        "",
    ));
    for (path, message) in [
        ("broken", "Invalid manifest entry for /broken"),
        ("absent", "Path not found in root site: /absent"),
        (
            "wrong",
            "Unable to download /wrong from any configured server.",
        ),
        (
            "missing",
            "Unable to download /missing from any configured server.",
        ),
    ] {
        let result = p
            .error(&["get", path, "--pubkey", &pubkey(), "-o", "unsafe.bin"])
            .await;
        contains(&result, &[message]);
        assert!(!p.dir.path().join("unsafe.bin").exists());
    }
    p.configure(json!({"servers":[]}));
    let error = p.error(&["get", "wrong", "-p", &pubkey()]).await;
    contains(&error, &["No download servers found"]);
}

#[tokio::test]
async fn put_reports_missing_targets_upload_failure_and_relay_rejection() {
    let p = Project::new().await;
    p.write("src/index.html", PAGE);
    let args = ["put", "src/index.html", "/", "--sec", SEC];
    p.relay.seed(sign(15128, CREATED, json!([]), ""));
    contains(&p.error(&args).await, &["No upload servers found"]);
    let original = sign(15128, CREATED + 1, json!([["server", p.server.url]]), "");
    p.relay.seed(original);
    contains(
        &p.error(&["put", "src", "/", "--sec", SEC]).await,
        &["Local path is not a file: src"],
    );
    p.server.state.lock().unwrap().forbidden.insert(hash(PAGE));
    contains(&p.error(&args).await, &["Failed to upload"]);
    assert!(p.published().is_empty());
    p.server.state.lock().unwrap().forbidden.clear();
    p.relay.state.lock().unwrap().reject = Some("blocked: test relay is read-only".into());
    contains(
        &p.error(&args).await,
        &["Failed to publish updated site manifest."],
    );
    assert!(p.published().is_empty());
    assert_eq!(p.server.state.lock().unwrap().blobs[&hash(PAGE)], PAGE);
}

#[tokio::test]
async fn site_download_respects_overwrite_and_falls_back_to_second_server() {
    let p = Project::new().await;
    let missing = Blossom::start().await;
    p.seed_site(Some("docs"));
    p.write("copy/index.html", "personal changes");
    let servers = format!("{},{}", missing.url, p.server.url);
    let mut args = vec![
        "dl", "-d", "docs", "--sec", SEC, "-o", "copy", "-s", &servers, "-v",
    ];
    let first = p.ok(&args).await;
    contains(
        &first,
        &[
            "Found 2 files to download.",
            "Successfully downloaded: 1 files",
            "Skipped: 1 files",
            "File already exists (use --overwrite to replace)",
            "Downloaded files:",
        ],
    );
    assert_eq!(p.read("copy/index.html"), b"personal changes");
    assert_eq!(p.read("copy/assets/picture.bin"), ASSET);
    assert_eq!(missing.calls(Method::GET), [hash(ASSET)]);
    assert_eq!(p.server.calls(Method::GET), [hash(ASSET)]);
    args.push("--overwrite");
    let second = p.ok(&args).await;
    contains(&second, &["Successfully downloaded: 2 files"]);
    assert_eq!(p.read("copy/index.html"), PAGE);
    assert_eq!(p.read("copy/assets/picture.bin"), ASSET);
}

#[tokio::test]
async fn download_reports_partial_failure_and_contains_remote_paths() {
    let p = Project::new().await;
    let id = p.server.seed(PAGE);
    p.write("outside.txt", b"unchanged");
    p.relay.seed(sign(
        15128,
        CREATED,
        json!([
            ["path", "/index.html", id],
            ["path", "/../outside.txt", id],
            ["path", "/unavailable", hash(ASSET)],
        ]),
        "",
    ));
    let output = p.ok(&["download", "-p", &pubkey(), "--overwrite"]).await;
    contains(
        &output,
        &[
            "Successfully downloaded: 1 files",
            "Failed: 2 files",
            "Failed downloads:",
            "Failed to download from any server",
            "/../outside.txt",
        ],
    );
    assert_eq!(p.read("downloads/index.html"), PAGE);
    assert_eq!(p.read("outside.txt"), b"unchanged");
    assert!(!p.dir.path().join("downloads/unavailable").exists());
}

#[tokio::test]
async fn get_keeps_stdout_binary_clean_and_reports_output_filesystem_errors() {
    let p = Project::new().await;
    p.seed_site(None);
    p.write(".nsite/config.yaml", "legacy");
    let owner = pubkey();
    let args = ["get", "assets/picture.bin", "--pubkey", &owner];
    assert_eq!(p.run(&args, 0).await.stdout, ASSET);
    p.write("blocker", "file");
    let mut save = args.to_vec();
    save.extend(["-o", "blocker/logo.bin"]);
    contains(&p.error(&save).await, &["blocker"]);
    assert_eq!(p.read("blocker"), b"file");
    let output = p
        .error(&["get", "/index.html", "-p", &owner, "-o", ".nsite"])
        .await;
    contains(&output, &[".nsite"]);
    assert!(p.dir.path().join(".nsite/config.json").is_file());
    p.ok(&["get", "index.html", "-p", &owner, "-o", "copy.html"])
        .await;
    assert_eq!(p.read("copy.html"), PAGE);
}
