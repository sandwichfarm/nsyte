//! Independent, bounded worker queues for each Blossom server. A slow server
//! or retry must not block other servers or change manifest ordering.

use super::{Deployment, Plan, display};
use crate::{
    FileEntry,
    blossom::{self, UPLOAD_AUTH_BATCH_SIZE, UploadResult},
    files,
    ui::{self, Logger, ProgressData, ProgressRenderer, ServerProgress},
};
use anyhow::{Result, ensure};
use futures_util::{StreamExt, future::join_all, stream};
use std::{path::Path, sync::Mutex, time::Instant};
use zeroize::Zeroizing;

pub(super) struct FileResult {
    pub file: FileEntry,
    /// Results in the order of the configured servers, independent of timing.
    pub servers: Vec<UploadResult>,
}

impl FileResult {
    pub fn success(&self) -> bool {
        self.servers.iter().any(|outcome| outcome.error.is_none())
    }

    pub fn skipped(&self) -> bool {
        !self.servers.is_empty() && self.servers.iter().all(|outcome| outcome.already_exists)
    }
}

struct Prepared {
    files: Vec<FileEntry>,
    bytes: Vec<Vec<u8>>,
    errors: Vec<(String, String)>,
}

impl Prepared {
    fn load(dir: &Path, files: Vec<FileEntry>) -> Self {
        let mut prepared = Self {
            files: Vec::with_capacity(files.len()),
            bytes: Vec::with_capacity(files.len()),
            errors: Vec::new(),
        };
        for file in files {
            // load verifies the scanned digest before authorizing any bytes.
            match files::load(dir, &file) {
                Ok(data) => {
                    prepared.files.push(file);
                    prepared.bytes.push(data);
                }
                Err(error) => {
                    eprintln!(
                        "{}",
                        ui::red(ui::safe_text(ui::redact(&format!(
                            "Failed to load file {}: {error}",
                            file.path
                        ))))
                    );
                    prepared.errors.push((file.path, error.to_string()));
                }
            }
        }
        prepared
    }
}

pub(super) async fn send(
    deploy: &Deployment<'_>,
    dir: &Path,
    plan: Plan,
) -> Result<Vec<FileEntry>> {
    let dir = dir.to_path_buf();
    let prepared = tokio::task::spawn_blocking(move || Prepared::load(&dir, plan.files)).await?;
    ensure!(
        !prepared.files.is_empty(),
        "No files could be loaded for upload."
    );
    ensure!(
        !deploy.relays.is_empty(),
        "No relays provided for publishing events. Events must be published to relays to make the files accessible."
    );
    let servers = &deploy.config.servers;
    let count = prepared.files.len();
    let concurrency = deploy.args.number("concurrency", 4).max(1);
    let log = Logger::new("upload");
    deploy.status.update(format!("Uploading {count} files..."));
    let progress = Progress::new(servers, count);
    let started = Instant::now();
    progress.renderer.start();
    log.info(format!(
        "Starting upload of {count} files to {} servers with {concurrency} worker(s) per server",
        servers.len()
    ));
    let results = process(deploy, &prepared, &progress, concurrency, plan.force).await;
    progress.renderer.stop();
    let results = results?;
    let data = progress.data.into_inner().unwrap();
    log.info(format!(
        "Upload completed: {} succeeded, {} failed",
        data.completed, data.failed
    ));

    // Transpose the independent queues into one response per local path.
    let mut files: Vec<FileResult> = prepared
        .files
        .into_iter()
        .map(|file| FileResult {
            file,
            servers: Vec::with_capacity(servers.len()),
        })
        .collect();
    for server in results {
        for (file, result) in files.iter_mut().zip(server) {
            file.servers.push(result);
        }
    }

    let report = display::Report {
        files: &files,
        servers,
        errors: &prepared.errors,
        data: &data,
        started,
        force: plan.force,
        sync: deploy.args.flag("sync"),
        compact: deploy.args.flag("non-interactive") || ui::non_interactive(),
    };
    report.print(&progress.renderer);
    Ok(files
        .into_iter()
        .filter(FileResult::success)
        .map(|result| result.file)
        .collect())
}

/// Pre-sign once per batch, then share each authorization across servers.
async fn process(
    deploy: &Deployment<'_>,
    prepared: &Prepared,
    progress: &Progress,
    concurrency: usize,
    force: bool,
) -> Result<Vec<Vec<UploadResult>>> {
    progress.renderer.update(&progress.data.lock().unwrap());
    let mut tokens = Vec::new();
    for batch in prepared.files.chunks(UPLOAD_AUTH_BATCH_SIZE) {
        tokens.push(Zeroizing::new(
            blossom::batch_auth(&deploy.signer, batch).await?,
        ));
    }
    Logger::new("upload").info(format!(
        "Signed {} batch auth token(s) for {} files",
        tokens.len(),
        prepared.files.len()
    ));
    let queue = async |server: &String| {
        let mut results = stream::iter(prepared.files.iter().enumerate())
            .map(|(index, file)| {
                let auth = &tokens[index / UPLOAD_AUTH_BATCH_SIZE];
                async move {
                    progress.record(server, Change::Started);
                    let result = blossom::upload_authorized(
                        server,
                        &prepared.bytes[index],
                        file,
                        auth,
                        force,
                        |retrying| progress.record(server, Change::Retrying(retrying)),
                    )
                    .await;
                    progress.record(server, Change::Finished(&result));
                    (index, result)
                }
            })
            .buffer_unordered(concurrency.min(prepared.files.len()))
            .collect::<Vec<_>>()
            .await;
        results.sort_unstable_by_key(|(index, _)| *index);
        results.into_iter().map(|(_, result)| result).collect()
    };
    Ok(join_all(deploy.config.servers.iter().map(queue)).await)
}

struct Progress {
    renderer: ProgressRenderer,
    data: Mutex<ProgressData>,
}

enum Change<'a> {
    Started,
    Retrying(bool),
    Finished(&'a UploadResult),
}

impl Progress {
    fn new(servers: &[String], file_count: usize) -> Self {
        let total = servers.len() * file_count;
        let server_progress = servers
            .iter()
            .map(|server| {
                (
                    server.clone(),
                    ServerProgress {
                        total: file_count,
                        ..Default::default()
                    },
                )
            })
            .collect();
        Self {
            renderer: ProgressRenderer::new(total, servers),
            data: Mutex::new(ProgressData {
                total,
                server_progress,
                ..Default::default()
            }),
        }
    }

    fn record(&self, server: &str, change: Change<'_>) {
        let mut lock = self.data.lock().unwrap();
        let data = &mut *lock;
        let server = data
            .server_progress
            .get_mut(server)
            .expect("configured server");
        match change {
            Change::Started => data.in_progress += 1,
            Change::Retrying(true) => {
                data.retrying += 1;
                server.retrying += 1;
            }
            Change::Retrying(false) => {
                data.retrying = data.retrying.saturating_sub(1);
                server.retrying = server.retrying.saturating_sub(1);
            }
            Change::Finished(result) => {
                data.in_progress -= 1;
                if result.error.is_some() {
                    data.failed += 1;
                    server.failed += 1;
                } else {
                    data.completed += 1;
                    server.completed += 1;
                    if result.already_exists {
                        data.skipped += 1;
                        server.skipped += 1;
                    }
                }
                if server.completed + server.failed == server.total {
                    server.finished_at = Some(Instant::now());
                }
            }
        }
        self.renderer.update(data);
    }
}
