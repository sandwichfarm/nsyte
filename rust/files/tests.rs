use super::*;
use std::path::PathBuf;
use tempfile::tempdir;

fn entry(path: &str, digest: &str) -> FileEntry {
    FileEntry {
        path: path.to_owned(),
        sha256: digest.to_owned(),
        ..Default::default()
    }
}

fn write(root: &Path, path: &str, data: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn paths(scan: &Scan) -> Vec<&str> {
    scan.files.iter().map(|file| file.path.as_str()).collect()
}

#[test]
fn sha256_vectors() {
    assert_eq!(
        hash(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hash(b"Hello, World!"),
        "dffd6021bb2bd5b0af676290809ec3a53191dd81c7f70a4b28688a362182986f"
    );
}

#[test]
fn mime_types_match_the_original_content_type_headers() {
    for (name, expected) in [
        ("image.PNG", "image/png"),
        ("script.js", "text/javascript; charset=UTF-8"),
        ("bundle.MJS", "text/javascript; charset=UTF-8"),
        ("node.cjs", "application/node"),
        ("styles.css", "text/css; charset=UTF-8"),
        ("/assets/data.json", "application/json; charset=UTF-8"),
        ("a.min.js.map", "application/json; charset=UTF-8"),
        ("index.html", "text/html; charset=UTF-8"),
        (
            "site.webmanifest",
            "application/manifest+json; charset=UTF-8",
        ),
        ("icon.svg", "image/svg+xml"),
        ("favicon.ico", "image/vnd.microsoft.icon"),
        ("font.woff", "font/woff"),
        ("video.ts", "video/mp2t"),
        ("readme.md", "text/markdown; charset=UTF-8"),
        ("hello.txt", "text/plain; charset=UTF-8"),
        ("archive.tar.gz", "application/gzip"),
        ("module.wasm", "application/wasm"),
        ("file", "application/octet-stream"),
        (".html", "application/octet-stream"),
        ("file.unknown", "application/octet-stream"),
    ] {
        assert_eq!(content_type(name), expected, "{name}");
    }
    let table = include_str!("content-types.tsv");
    assert_eq!(table.lines().count(), 1208);
    let mut previous = "";
    for row in table.lines() {
        let (extension, expected) = row.split_once('\t').unwrap();
        assert!(extension > previous);
        assert!(expected.contains('/'));
        assert_eq!(content_type(&format!("asset.{extension}")), expected);
        previous = extension;
    }
}

#[test]
fn unicode_collation_matches_locale_compare() {
    let mut names = [
        "1",
        "2",
        "11",
        "A",
        "a",
        "aa",
        "AA",
        "Aa",
        "aA",
        "a-A",
        "a_A",
        "a.A",
        "a A",
        "a!A",
        "a9",
        "a/a",
        ".well-known",
        "[a]",
        "@",
        "_file",
        "-file",
        "漢",
        "Ä",
        "file",
    ];
    names.sort_by(|a, b| path_order(a, b));
    assert_eq!(
        names,
        [
            "_file",
            "-file",
            ".well-known",
            "[a]",
            "@",
            "1",
            "11",
            "2",
            "a",
            "A",
            "Ä",
            "a A",
            "a_A",
            "a-A",
            "a!A",
            "a.A",
            "a/a",
            "a9",
            "aa",
            "aA",
            "Aa",
            "AA",
            "file",
            "漢"
        ]
    );
}

#[test]
fn empty_missing_and_single_file_roots_yield_empty_scans() {
    let temp = tempdir().unwrap();
    assert_eq!(scan(temp.path()).unwrap(), Scan::default());
    assert_eq!(scan(&temp.path().join("missing")).unwrap(), Scan::default());
    write(temp.path(), "single", "text");
    assert_eq!(scan(&temp.path().join("single")).unwrap(), Scan::default());
}

#[test]
fn scan_and_load_binary_text_nested_and_empty_files() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let large: Vec<_> = (0..1_000_000).map(|i| (i % 256) as u8).collect();
    let files = [
        ("a/b/c/d/deep.txt", b"Hello, World!".as_slice()),
        ("file with spaces.txt", "漢字".as_bytes()),
        ("file-with-dashes.txt", b""),
        ("file_with_underscores.md", b"# Title"),
        ("file.multiple.dots.txt", b"multiple"),
        ("漢字.txt", b"unicode"),
        ("index.html", b"<h1>Home</h1>"),
        ("nested/content.bin", large.as_slice()),
    ];
    for (name, data) in files {
        write(root, name, data);
    }
    let scan = scan_from(root, Path::new(".")).unwrap();
    assert_eq!(scan.files.len(), files.len());
    assert!(scan.ignored.is_empty());
    assert!(
        scan.files
            .is_sorted_by(|a, b| !path_order(&a.path, &b.path).is_gt())
    );
    for (name, data) in files {
        let file = scan
            .files
            .iter()
            .find(|f| f.path == format!("/{name}"))
            .unwrap();
        assert_eq!(file.size, data.len() as u64);
        assert_eq!(file.sha256, hash(data));
        assert_eq!(file.content_type, content_type(name));
        assert_eq!(load(&root.join("."), file).unwrap(), data);
    }
}

#[test]
fn deploy_does_not_read_changed_missing_or_non_regular_files() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let file = entry("/nested/file", &hash(b"original"));
    assert!(
        load(root, &file)
            .unwrap_err()
            .to_string()
            .contains("Failed to load file")
    );
    write(root, "nested/file", "modified");
    assert!(
        load(root, &file)
            .unwrap_err()
            .to_string()
            .contains("changed since scanning")
    );
    assert!(local_path(root, &entry("/nested", "")).is_err());
    assert!(local_path(&root.join("missing"), &file).is_err());
}

#[test]
fn default_ignore_rules_skip_hidden_segments_except_well_known() {
    let temp = tempdir().unwrap();
    assert_eq!(DEFAULT_IGNORE_PATTERNS.len(), 7);
    let rules = IgnoreRules::read(temp.path());
    for name in [
        ".git/config",
        ".DS_Store",
        "node_modules/package.json",
        ".nsyte-ignore",
        ".nsite-ignore",
        ".nsite/config.json",
        ".vscode/settings.json",
        ".env",
        "nested/.secret/test",
        ".well-known/.hidden",
        "a/.well-known-other",
    ] {
        assert!(rules.ignored(name, false), "{name}");
    }
    for name in [
        ".well-known/nostr.json",
        "nested/.well-known/file",
        "nested/node_modules/x",
        "a.b",
    ] {
        assert!(!rules.ignored(name, false), "{name}");
    }
    assert!(rules.ignored(".git", true));
    assert!(!rules.ignored(".well-known/", true));
    // A trailing globstar excludes descendants, not the directory entry itself.
    assert!(!rules.ignored("node_modules", true));
    assert!(rules.ignored(r"node_modules\pkg", false));
    fs::create_dir(temp.path().join(".nsyte-ignore")).unwrap();
    let unreadable = IgnoreRules::read(temp.path());
    assert!(!unreadable.has_file());
    assert!(unreadable.ignored("node_modules/pkg", false));
}

#[test]
fn rule_order_includes_children_even_beneath_ignored_directories() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        ".nsyte-ignore",
        "\u{feff} # comments\r\n \r\n*.log\r\n !important.log \r\ntemp/\n!temp/keep\n!.git/config\n",
    );
    for name in [
        "nested/x",
        "node_modules/pkg",
        ".git/config",
        ".well-known/info",
        "temp/ignored",
        "temp/keep",
        "nested/test.log",
        "test.log",
        "important.log",
        "other.LOG",
    ] {
        write(root, name, "");
    }
    let result = scan_from(root, root).unwrap();
    assert_eq!(
        paths(&result),
        [
            "/.git/config",
            "/.well-known/info",
            "/important.log",
            "/nested/test.log",
            "/nested/x",
            "/other.LOG",
            "/temp/keep"
        ]
    );
    assert_eq!(
        result.ignored,
        [
            ".git/",
            ".nsyte-ignore",
            "node_modules/pkg",
            "temp/",
            "temp/ignored",
            "test.log"
        ]
    );
}

#[test]
fn working_directory_rules_and_target_dotfile_detection_have_distinct_roots() {
    let temp = tempdir().unwrap();
    let cwd = temp.path();
    write(cwd, ".nsyte-ignore", ".sveltekit/output/**/remove.*\n*.log");
    let target = cwd.join(".sveltekit/output");
    write(&target, ".nsyte-ignore", "*.js");
    for file in [
        "main.js",
        "remove.css",
        "dir/remove.js",
        ".env",
        "nested/log.log",
        ".well-known/data",
    ] {
        write(&target, file, "");
    }
    let result = scan_from(cwd, Path::new("unused/../.sveltekit/output/")).unwrap();
    assert_eq!(
        paths(&result),
        ["/.well-known/data", "/main.js", "/nested/log.log"]
    );
    assert_eq!(
        result.ignored,
        [
            ".sveltekit/output/.env",
            ".sveltekit/output/.nsyte-ignore",
            ".sveltekit/output/dir/remove.js",
            ".sveltekit/output/remove.css"
        ]
    );
    assert_eq!(scan_from(cwd, &target).unwrap(), result);
    let adjacent = cwd.join("other");
    write(&adjacent, ".nsyte-ignore", "../.sveltekit/output/main.js");
    let result = scan_from(&adjacent, &target).unwrap();
    assert!(
        result
            .ignored
            .contains(&"../.sveltekit/output/main.js".to_owned())
    );
    assert!(paths(&result).contains(&"/remove.css"));
    assert_eq!(
        paths::relative(cwd, Path::new("unrelated")),
        PathBuf::from("unrelated")
    );
}

#[test]
fn glob_punctuation_is_literal_outside_its_own_group_syntax() {
    let temp = tempdir().unwrap();
    write(
        temp.path(),
        ".nsyte-ignore",
        "exports/report}v1.txt\ncontacts/alice,bob.txt\nvendor/@scope/package+v1!.js\n\
         notes/a|b.txt\nnotes/final).md\npages/{one|two,three)}.html\ncontent/@(x|y).md\n",
    );
    let rules = IgnoreRules::read(temp.path());
    // Test path matching directly. Some filesystems disallow literal pipes.
    for path in [
        "exports/report}v1.txt",
        "contacts/alice,bob.txt",
        "vendor/@scope/package+v1!.js",
        "notes/a|b.txt",
        "notes/final).md",
        "pages/one|two.html",
        "pages/three).html",
        "content/x.md",
        "content/y.md",
    ] {
        assert!(rules.ignored(path, false), "{path}");
    }
    for path in [
        "exports/reportv1.txt",
        "contacts/alice.txt",
        "vendor/scope/packagev1.js",
        "notes/a.txt",
        "notes/b.txt",
        "notes/final.md",
        "pages/one.html",
        "pages/two.html",
        "pages/three.html",
        "content/x|y.md",
    ] {
        assert!(!rules.ignored(path, false), "{path}");
    }
}

#[test]
fn globstar_classes_braces_and_extended_patterns_match_expected_entries() {
    let temp = tempdir().unwrap();
    let patterns = r"
        !
        /absolute
        build//**/*.{js,css}
        log[[:digit:]].txt
        theme[!ab].txt
        caret[^a]
        page?.html
        src/@(a|b)-+(x|y).ts
        test/?(draft-)file
        css/*(old-)style
        public/!(keep|safe).js
        release***.txt
        literal\*
        literal[[]
        class[\-]
        cache/
        ignored
        [z-a]
        [[[invalid
        trailing\
        class[\
        {unclosed
        valid-after-invalid
    ";
    #[cfg(windows)]
    let patterns = patterns.replace('\\', "`");
    write(temp.path(), ".nsyte-ignore", patterns);
    let rules = IgnoreRules::read(temp.path());
    for name in [
        "/absolute",
        "build/a.js",
        "build/css/theme.css",
        "build/a/b/c/d.js",
        "log3.txt",
        "themec.txt",
        "caret^",
        "careta",
        "page漢.html",
        "src/a-xyx.ts",
        "src/b-x.ts",
        "test/draft-file",
        "test/file",
        "css/old-old-style",
        "css/style",
        "public/other.js",
        "release-beta.txt",
        "literal*",
        "literal[",
        "class-",
        "cache/file",
        "ignored",
        "[[[invalid",
        "{unclosed",
        "valid-after-invalid",
    ] {
        assert!(rules.ignored(name, false), "{name}");
    }
    for name in [
        "absolute",
        "build/file.html",
        "build/a.CSS",
        "a/build/b.js",
        "logx.txt",
        "themeb.txt",
        "caretx",
        "pagexy.html",
        "src/c-x.ts",
        "src/a-.ts",
        "test/draft-draft-file",
        "css/new-style",
        "public/keep.js",
        "public/safe2.js",
        "release/a.txt",
        "literal123",
        "cache",
        "ignored/file",
        "valid",
    ] {
        assert!(!rules.ignored(name, false), "{name}");
    }
    assert!(rules.ignored("cache", true));
    assert!(rules.ignored("cache/", true));
    assert!(rules.ignored("ignored", true));
}

#[test]
fn compare_consumes_duplicate_paths_in_order_and_preserves_input_order() {
    let local = [
        entry("/new", "a"),
        entry("/file.TXT", "1"),
        entry("/file.txt", "2"),
        entry("/changed", "different"),
        entry("/missing-hash", ""),
        entry("relative", "same"),
        entry("/last", "z"),
    ];
    let remote = [
        entry("/old", "abc"),
        entry("///FILE.txt", "1"),
        entry("/changed", "original"),
        entry("/FILE.TXT", "2"),
        entry("/relative", "same"),
        entry("/missing-hash", ""),
        entry("/file.txt", "extra"),
        entry("relative", "same"),
    ];
    let result = compare(&local, &remote);
    assert_eq!(
        result.existing,
        [local[1].clone(), local[2].clone(), local[5].clone()]
    );
    assert_eq!(
        result.to_transfer,
        [
            local[0].clone(),
            local[3].clone(),
            local[4].clone(),
            local[6].clone()
        ]
    );
    assert_eq!(
        result.to_delete,
        [remote[0].clone(), remote[4].clone(), remote[6].clone()]
    );
    assert_eq!(compare(&[], &[]), Comparison::default());
    assert_eq!(compare(&[], &remote).to_delete, remote);
    assert_eq!(compare(&local, &[]).to_transfer, local);
}

#[test]
fn safe_paths_stay_under_the_selected_output() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("not-created");
    for name in [
        "index.html",
        "nested/a b.txt",
        ".well-known/data",
        "漢字/file",
        "100% literal",
        "dir/..data",
    ] {
        assert_eq!(
            safe_path(&root, &format!("/{name}")).unwrap(),
            root.join(name)
        );
        assert_eq!(safe_path(&root, name).unwrap(), root.join(name));
    }
    assert!(!root.exists());
    assert!(safe_path(&root.join("bad\0root"), "x.txt").is_err());
    write(&root, "nested/file.txt", "data");
    assert_eq!(
        safe_path(&root, "/nested/file.txt").unwrap(),
        root.join("nested/file.txt")
    );
    for name in [
        "",
        "/",
        "/./",
        ".",
        "..",
        "a/..",
        "a/./b",
        "../file",
        "/../../file",
        "a//b",
        "//host/share",
        "/dir/",
        "C:/file",
        r"C:\file",
        r"\\server\share",
        r"/dir\..\file",
        "file:stream",
        "a/\0b",
        "a/\nb",
        "nested/file.txt/not-a-dir",
    ] {
        assert!(safe_path(&root, name).is_err(), "{name:?}");
    }
}

#[cfg(unix)]
#[test]
fn symlink_safety_for_upload_and_download() {
    use std::os::unix::fs::symlink;
    let temp = tempdir().unwrap();
    let root = temp.path().join("site");
    write(&root, "dir/page.txt", "page");
    write(temp.path(), "outside/key", "private");
    symlink("dir/page.txt", root.join("copy.txt")).unwrap();
    symlink("dir", root.join("dir-link")).unwrap();
    symlink("../outside/key", root.join("external")).unwrap();
    symlink("../outside", root.join("outside")).unwrap();
    symlink("absent", root.join("dangling")).unwrap();
    symlink("loop", root.join("loop")).unwrap();
    let root_link = temp.path().join("alias");
    symlink(&root, &root_link).unwrap();

    for name in [
        "copy.txt",
        "dir-link/page.txt",
        "external",
        "outside/key",
        "dangling",
        "loop",
    ] {
        assert!(safe_path(&root, name).is_err(), "{name}");
    }
    assert!(safe_path(&root_link, "file").is_err());
    assert!(scan(&root.join("loop")).is_err());
    let scan = scan_from(temp.path(), &root).unwrap();
    assert_eq!(paths(&scan), ["/copy.txt", "/dir/page.txt"]);
    assert_eq!(scan_from(temp.path(), &root_link).unwrap(), scan);
    assert_eq!(load(&root_link, &scan.files[0]).unwrap(), b"page");
    for path in [
        "/external",
        "/outside/key",
        "/../outside/key",
        "/dangling",
        "/loop",
    ] {
        assert!(local_path(&root, &entry(path, "")).is_err(), "{path}");
    }
}

#[test]
fn windows_device_names_and_ambiguous_names_are_rejected() {
    for name in [
        "con.txt",
        "NUL",
        "LPT1",
        "aux.dat",
        "COM9",
        "com¹.doc",
        "a.",
        "b ",
        "conin$",
        "aux .txt",
        "what?.txt",
        "*.js",
    ] {
        assert!(!paths::windows_filename(name), "{name}");
    }
    assert!(paths::windows_filename("computer.txt"));
    assert!(paths::windows_filename("COM10.txt"));
    assert!(paths::windows_filename("COM.txt"));
}

#[test]
fn a_failed_read_is_not_reported_as_a_partial_digest() {
    struct Broken;
    impl io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("test read error"))
        }
    }
    let mut stream = io::Read::chain(b"prefix".as_slice(), Broken);
    assert_eq!(
        inspect_stream(&mut stream, "test.bin")
            .unwrap_err()
            .to_string(),
        "test read error"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_files_are_skipped_and_unreadable_directory_scans_fail() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempdir().unwrap();
    let root = temp.path();
    write(root, "a.txt", "a");
    write(root, "b.txt", "b");
    let file = root.join("b.txt");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged CI users can still read mode-000 files.
    let readable = File::open(&file).is_ok();
    let scan = scan_from(root, root).unwrap();
    assert!(paths(&scan).contains(&"/a.txt"));
    assert_eq!(paths(&scan).contains(&"/b.txt"), readable);
    assert_eq!(load(root, &entry("/b.txt", &hash(b"b"))).is_ok(), readable);
    let dir = root.join("locked");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&dir).is_ok();
    let result = scan_from(root, root);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result.is_ok(), readable);
}

#[test]
fn glob_alternatives_can_contain_slashes_and_wildcards_consume_utf16_units() {
    let temp = tempdir().unwrap();
    write(
        temp.path(),
        ".nsyte-ignore",
        "{a/b,b/c}\na/@(b/c|foo.js)\nsingle/?\ndouble/??\nclass/[!0-9]\nliteral/🤣",
    );
    let rules = IgnoreRules::read(temp.path());
    for name in [
        "a/b",
        "b/c",
        "a/b/c",
        "a/foo.js",
        "single/漢",
        "double/🤣",
        "class/é",
        "literal/🤣",
    ] {
        assert!(rules.ignored(name, false), "{name}");
    }
    for name in [
        "b",
        "c",
        "a/b/foo.js",
        "single/🤣",
        "double/漢",
        "class/🤣",
        "literal/😀",
    ] {
        assert!(!rules.ignored(name, false), "{name}");
    }
}

#[test]
fn windows_glob_separators_and_escapes() {
    assert_eq!(ignore::windows_glob(r"dist\**\*.css"), "dist/**/*.css");
    assert_eq!(ignore::windows_glob("a/`*/b"), r"a/\*/b");
    assert_eq!(ignore::windows_glob("dangling`"), "dangling`");
}
