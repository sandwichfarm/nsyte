use super::*;
use crate::transfer::tests::serve;
use axum::{Router, http::StatusCode};
use std::fs;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use tempfile::tempdir;
use tokio::sync::Barrier;

fn entry(path: &str, data: &[u8]) -> FileEntry {
    FileEntry {
        path: path.into(),
        sha256: files::hash(data),
        ..Default::default()
    }
}

#[tokio::test]
async fn verifies_mirrors_skips_without_fetch_and_replaces_on_request() {
    let dir = tempdir().unwrap();
    let file = entry("/path with spaces/file (1).html", b"verified");
    let output = dir.path().join("new");
    let target = output.join("path with spaces/file (1).html");
    let mirrors = [
        serve(Router::new().fallback(|| async { StatusCode::NOT_FOUND })).await,
        serve(Router::new().fallback(|| async { StatusCode::INTERNAL_SERVER_ERROR })).await,
        serve(Router::new().fallback(|| async { "corrupt" })).await,
        serve(Router::new().fallback(|| async { "verified" })).await,
    ];
    let failed = single(&file, &mirrors[0..3], &output, false, false)
        .await
        .unwrap_err();
    assert_eq!(
        failed.to_string(),
        "Failed to download from any server (tried 3 servers)"
    );
    assert!(!target.exists());
    let saved = single(&file, &mirrors, &output, false, true).await.unwrap();
    assert!(matches!(saved, Outcome::Saved(path) if path == target));
    assert_eq!(fs::read(&target).unwrap(), b"verified");
    fs::write(&target, b"local").unwrap();
    let skipped = single(&file, &[], &output, false, false).await.unwrap();
    assert!(matches!(skipped, Outcome::Skipped(path) if path == target));
    assert_eq!(fs::read(&target).unwrap(), b"local");
    assert!(single(&file, &[], &output, true, false).await.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"local");
    single(&file, &mirrors, &output, true, false).await.unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"verified");
}

#[test]
fn save_never_clobbers_a_concurrent_writer_and_does_not_follow_untrusted_paths() {
    let root = tempdir().unwrap();
    let output = root.path().join("out");
    let outfile = output.join("page");
    assert!(matches!(
        save(&output, "/page", b"first", false).unwrap(),
        Outcome::Saved(_)
    ));
    assert!(matches!(
        save(&output, "/page", b"late", false).unwrap(),
        Outcome::Skipped(_)
    ));
    assert_eq!(fs::read(&outfile).unwrap(), b"first");
    for path in [
        "/../outside",
        "a/../../outside",
        "\\outside",
        "C:/outside",
        "//outside",
        "/a\0b",
    ] {
        assert!(save(&output, path, b"x", true).is_err());
    }
    assert!(!root.path().join("outside").exists());
    fs::create_dir(output.join("folder")).unwrap();
    assert!(save(&output, "folder", b"bad", false).is_err());
    assert!(save(&output, "folder", b"bad", true).is_err());
    assert!(save(&output, "page/sub", b"bad", true).is_err());
    assert_eq!(fs::read_dir(&output).unwrap().count(), 2);

    #[cfg(unix)]
    {
        let original = root.path().join("outside");
        fs::write(&original, b"keep").unwrap();
        std::os::unix::fs::symlink(&original, output.join("link")).unwrap();
        assert!(save(&output, "link", b"replace", true).is_err());
        assert_eq!(fs::read(original).unwrap(), b"keep");
        std::os::unix::fs::symlink(root.path(), output.join("dirlink")).unwrap();
        assert!(save(&output, "dirlink/unexpected", b"bad", true).is_err());
        assert!(!root.path().join("unexpected").exists());
    }
}

#[test]
fn removed_destination_during_install_is_an_error_and_cleans_up_the_temporary_file() {
    let dir = tempdir().unwrap();
    let output = dir.path().join("site");
    fs::create_dir(&output).unwrap();
    let mut temporary = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    temporary.write_all(b"download").unwrap();
    let path = temporary.path().to_owned();

    // Simulate another process removing the destination between the write and rename.
    let target = output.join("index.html");
    fs::remove_dir(&output).unwrap();
    let error = install(temporary, target, false).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<tempfile::PersistError>()
            .unwrap()
            .error
            .kind(),
        ErrorKind::NotFound
    );
    drop(error);
    assert!(!path.exists());
    assert!(!output.exists());
}

#[tokio::test]
async fn first_skipped_file_sets_the_summary_directory_even_when_the_next_file_is_saved() {
    let dir = tempdir().unwrap();
    let existing = dir.path().join("assets");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("logo.svg"), b"local").unwrap();
    let files = [
        entry("/assets/logo.svg", b"remote"),
        entry("/index.html", b"page"),
    ];
    let server = serve(Router::new().fallback(|| async { "page" })).await;
    let report = download_files(&files, &[server], dir.path(), false, false).await;
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.saved.len(), 1);
    assert_eq!(fs::read(existing.join("logo.svg")).unwrap(), b"local");
    assert_eq!(fs::read(dir.path().join("index.html")).unwrap(), b"page");
    assert!(
        ui::strip_ansi(&report.summary())
            .ends_with(&format!("📂 Files saved to: {}", existing.display()))
    );
}

#[tokio::test]
async fn batches_three_at_a_time_and_keeps_manifest_order_in_report() {
    let root = tempdir().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let highest = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(3));
    let handler = {
        let requests = requests.clone();
        let highest = highest.clone();
        move || {
            let requests = requests.clone();
            let highest = highest.clone();
            let active = active.clone();
            let barrier = barrier.clone();
            async move {
                highest.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                if requests.fetch_add(1, Ordering::SeqCst) < 3 {
                    barrier.wait().await;
                }
                active.fetch_sub(1, Ordering::SeqCst);
                "bytes"
            }
        }
    };
    let server = serve(Router::new().fallback(handler)).await;
    let files = [
        "/z",
        "/x",
        "/y",
        "/nested/page",
        "/existing",
        "/wrong",
        "../escape",
    ]
    .map(|name| entry(name, if name == "/wrong" { b"no" } else { b"bytes" }));
    fs::write(root.path().join("existing"), b"mine").unwrap();
    let report = tokio::time::timeout(
        Duration::from_secs(8),
        download_files(&files, &[server], root.path(), false, false),
    )
    .await
    .unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 5);
    assert_eq!(highest.load(Ordering::SeqCst), 3);
    assert_eq!(
        (
            report.saved.len(),
            report.skipped.len(),
            report.failed.len()
        ),
        (4, 1, 2)
    );
    assert_eq!(fs::read(root.path().join("nested/page")).unwrap(), b"bytes");
    assert_eq!(fs::read(root.path().join("existing")).unwrap(), b"mine");
    assert!(!root.path().join("wrong").exists());
    let summary = ui::strip_ansi(&report.summary());
    assert!(summary.starts_with("\n📁 Download Summary:\n✅ Successfully downloaded: 4 files\n⏭️  Skipped: 1 files\n❌ Failed: 2 files"));
    assert!(summary.find("   /z →").unwrap() < summary.find("   /x →").unwrap());
    assert!(summary.contains(
        "\n⏭️  Skipped files:\n   /existing (File already exists (use --overwrite to replace))"
    ));
    assert!(summary.contains(
        "\n❌ Failed downloads:\n   /wrong: Failed to download from any server (tried 1 servers)"
    ));
    assert!(summary.contains("   ../escape: Unsafe file path"));
    assert!(summary.ends_with(&format!("📂 Files saved to: {}", root.path().display())));
}

#[tokio::test]
async fn first_failed_entry_keeps_the_default_download_directory_in_the_footer() {
    let root = tempdir().unwrap();
    let entries = [entry("../escape", b"private"), entry("/page", b"content")];
    let server = serve(Router::new().fallback(|| async { "content" })).await;
    let report = download_files(&entries, &[server], root.path(), false, false).await;
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.saved.len(), 1);
    assert_eq!(fs::read(root.path().join("page")).unwrap(), b"content");
    // The Deno summary uses results[0].savedPath, even after a later success.
    assert!(ui::strip_ansi(&report.summary()).ends_with("📂 Files saved to: ./downloads"));
}

#[tokio::test]
async fn empty_and_failed_downloads_use_default_footer_and_omit_empty_sections() {
    let root = tempdir().unwrap();
    let empty = download_files(&[], &[], root.path(), false, false).await;
    assert_eq!(
        ui::strip_ansi(&empty.summary()),
        "\n📁 Download Summary:\n✅ Successfully downloaded: 0 files\n\n📂 Files saved to: ./downloads"
    );
    let file = entry("/page", b"content");
    let report = download_files(&[file], &[], root.path(), false, false).await;
    assert_eq!(
        report.failed,
        ["   /page: Failed to download from any server (tried 0 servers)"]
    );
    assert!(ui::strip_ansi(&report.summary()).ends_with("📂 Files saved to: ./downloads"));
}

#[test]
fn report_matches_joined_relative_paths_and_renders_unsafe_names_as_text() {
    let mut report = Report::default();
    report.record(
        &entry("/file", b""),
        Ok(Outcome::Saved("./foo/../file".into())),
    );
    report.record(
        &entry("/file2", b""),
        Ok(Outcome::Saved("./downloads/file2".into())),
    );
    report.record(
        &entry("/\x1b[2J", b""),
        Err(anyhow::anyhow!("Unsafe file path")),
    );
    assert_eq!(report.directory, Some(PathBuf::from(".")));
    assert_eq!(report.saved[0], "   /file → file");
    assert_eq!(
        report.saved[1],
        format!(
            "   /file2 → {}",
            Path::new("downloads").join("file2").display()
        )
    );
    assert_eq!(report.failed[0], "   /�[2J: Unsafe file path");
    assert_eq!(
        display_target(Path::new("../file")),
        PathBuf::from("../file")
    );
    assert_eq!(
        display_target(Path::new("/../file")),
        PathBuf::from("/file")
    );
}

#[cfg(unix)]
#[test]
fn replacement_preserves_restrictive_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let path = dir.path().join("file");
    fs::write(&path, "original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    save(dir.path(), "file", b"new", true).unwrap();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn summary_matches_the_download_command_for_one_of_each_outcome() {
    let mut report = Report::default();
    report.record(
        &entry("/a", b""),
        Ok(Outcome::Saved("./downloads/a".into())),
    );
    report.record(
        &entry("/b", b""),
        Ok(Outcome::Skipped("./downloads/b".into())),
    );
    report.record(
        &entry("/c", b""),
        Err(anyhow::anyhow!(
            "Failed to download from any server (tried 2 servers)"
        )),
    );
    let local = Path::new("downloads").join("a");
    assert_eq!(
        ui::strip_ansi(&report.summary()),
        format!(
            "\n📁 Download Summary:\n✅ Successfully downloaded: 1 files\n⏭️  Skipped: 1 files\n❌ Failed: 1 files\n\n✅ Downloaded files:\n   /a → {}\n\n⏭️  Skipped files:\n   /b (File already exists (use --overwrite to replace))\n\n❌ Failed downloads:\n   /c: Failed to download from any server (tried 2 servers)\n\n📂 Files saved to: downloads",
            local.display()
        )
    );
}
