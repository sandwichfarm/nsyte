//! Local static file preview. Never serve a dotfile, symlink or special file.
use std::{
    fs::Metadata,
    io::{self, SeekFrom},
    path::{Path, PathBuf},
};

use anyhow::Result;
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Method, StatusCode as Status, Uri, header},
    response::Response,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, SecondsFormat, Utc};
use futures_util::stream;
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt},
};

use super::{byte_range, header_value, pages, response};
use crate::{files, ui};

pub(super) async fn router(dir: &str, port: u16) -> Result<Router> {
    let path = std::env::current_dir()?.join(dir);
    if !fs::metadata(&path).await.is_ok_and(|meta| meta.is_dir()) {
        eprintln!(
            "{}",
            ui::red(format!(
                "Directory not found: {}",
                ui::safe_text(&path.to_string_lossy())
            ))
        );
        return Err(crate::Exit(1).into());
    }
    let path = fs::canonicalize(path).await?;
    println!("{}", ui::green("\n🚀 Starting local nsite server"));
    println!(
        "{}",
        ui::cyan(format!("📁 Serving directory: {}", path.display()))
    );
    println!(
        "{}",
        ui::cyan(format!("🌐 Server URL: http://localhost:{port}"))
    );
    Ok(Router::new().fallback(handle).with_state(path))
}

fn error(status: Status) -> Response {
    response(
        status,
        "text/plain;charset=UTF-8",
        status.canonical_reason().unwrap_or_default(),
    )
}

fn io_error(err: io::Error) -> Response {
    match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => error(Status::NOT_FOUND),
        _ => {
            ui::Logger::new("serve").debug(err.to_string());
            error(Status::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn handle(
    State(root): State<PathBuf>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET {
        return error(Status::METHOD_NOT_ALLOWED);
    }
    let result = serve(&root, &uri, &headers).await.unwrap_or_else(io_error);
    println!(
        "[{}] [{method}] {} {}",
        Utc::now().format("%F %T"),
        ui::redact(uri.path()),
        result.status().as_u16()
    );
    result
}

fn redirect(uri: &Uri, headers: &HeaderMap, path: &str) -> Response {
    let host = header_value(headers, "host");
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return error(Status::BAD_REQUEST);
    };
    let mut url = url::Url::parse("http://localhost/").unwrap();
    url.set_path(path);
    url.set_query(uri.query());
    let location = format!("http://{authority}{}", &url[url::Position::BeforePath..]);
    Response::builder()
        .status(Status::MOVED_PERMANENTLY)
        .header(header::LOCATION, location)
        .body(Body::empty())
        .unwrap()
}

async fn serve(root: &Path, uri: &Uri, headers: &HeaderMap) -> io::Result<Response> {
    let Ok(path) = percent_decode_str(uri.path()).decode_utf8() else {
        return Ok(error(Status::BAD_REQUEST));
    };
    if path.contains(['\\', '\0']) || path.split('/').any(|p| p.starts_with('.')) {
        return Ok(error(Status::NOT_FOUND));
    }
    if path.contains("//") {
        let mut normalized = String::from("/");
        normalized.push_str(
            &path
                .split('/')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("/"),
        );
        if path.ends_with('/') && normalized != "/" {
            normalized.push('/');
        }
        return Ok(redirect(uri, headers, &normalized));
    }
    let relative = path.trim_matches('/');
    let target = if relative.is_empty() {
        root.to_owned()
    } else if let Ok(target) = files::safe_path(root, relative) {
        target
    } else {
        return Ok(error(Status::NOT_FOUND));
    };
    let meta = fs::symlink_metadata(&target).await?;
    if meta.is_file() {
        if path.ends_with('/') {
            return Ok(redirect(uri, headers, path.trim_end_matches('/')));
        }
        return file_response(&target, &meta, headers).await;
    }
    if !meta.is_dir() {
        return Ok(error(Status::NOT_FOUND));
    }
    if !path.ends_with('/') {
        return Ok(redirect(uri, headers, &format!("{path}/")));
    }
    let index = target.join("index.html");
    if let Ok(meta) = fs::symlink_metadata(&index).await
        && meta.is_file()
    {
        return file_response(&index, &meta, headers).await;
    }
    let mut result = response(
        Status::OK,
        "text/html; charset=UTF-8",
        listing(&target, relative).await?,
    );
    result
        .headers_mut()
        .insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    Ok(result)
}

fn validators(
    headers: &mut HeaderMap,
    request: &HeaderMap,
    len: u64,
    time: std::time::SystemTime,
) -> bool {
    let date = DateTime::<Utc>::from(time);
    let date_str = date.format("%a, %d %b %Y %T GMT").to_string();
    let digest = STANDARD.encode(Sha256::digest(
        date.to_rfc3339_opts(SecondsFormat::Millis, true),
    ));
    let tag = format!("W/\"{:x}-{}\"", len, &digest[..27]);
    headers.insert(header::ETAG, tag.parse().unwrap());
    headers.insert(header::LAST_MODIFIED, date_str.parse().unwrap());
    if request.contains_key(header::IF_NONE_MATCH) {
        return header_value(request, "if-none-match")
            .split(',')
            .map(str::trim)
            .any(|value| value == "*" || value.trim_start_matches("W/") == &tag[2..]);
    }
    DateTime::parse_from_rfc2822(header_value(request, "if-modified-since"))
        .is_ok_and(|since| since.timestamp() >= date.timestamp())
}

async fn file_response(path: &Path, meta: &Metadata, request: &HeaderMap) -> io::Result<Response> {
    let len = meta.len();
    let mime = files::content_type(&path.to_string_lossy());
    let mut result = response(Status::OK, &mime, Body::empty());
    result
        .headers_mut()
        .insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    if meta
        .modified()
        .is_ok_and(|time| validators(result.headers_mut(), request, len, time))
    {
        *result.status_mut() = Status::NOT_MODIFIED;
        return Ok(result);
    }
    let mut file = fs::File::open(path).await?;
    let count = if let Some((start, end)) = byte_range(header_value(request, "range"), len) {
        if start > end {
            *result.status_mut() = Status::RANGE_NOT_SATISFIABLE;
            result.headers_mut().insert(
                header::CONTENT_RANGE,
                format!("bytes */{len}").parse().unwrap(),
            );
            *result.body_mut() = Body::from("Range Not Satisfiable");
            return Ok(result);
        }
        *result.status_mut() = Status::PARTIAL_CONTENT;
        result.headers_mut().insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{len}").parse().unwrap(),
        );
        file.seek(SeekFrom::Start(start)).await?;
        end - start + 1
    } else {
        len
    };
    result
        .headers_mut()
        .insert(header::CONTENT_LENGTH, count.into());
    // Backpressure comes from the response body. A client disconnect drops
    // the file handle, even while streaming a single range of a large asset.
    *result.body_mut() = Body::from_stream(stream::try_unfold(
        file.take(count),
        |mut file| async move {
            let mut bytes = Vec::with_capacity(64 * 1024);
            let read = file.read_buf(&mut bytes).await?;
            Ok::<_, io::Error>((read != 0).then_some((bytes, file)))
        },
    ));
    Ok(result)
}

#[cfg(unix)]
fn mode(meta: &Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    let mut label = if meta.is_dir() { "d" } else { "-" }.to_owned();
    for shift in [6, 3, 0] {
        label.push(' ');
        for (bit, symbol) in [(4, 'r'), (2, 'w'), (1, 'x')] {
            label.push(if (meta.mode() >> shift) & bit != 0 {
                symbol
            } else {
                '-'
            });
        }
    }
    label
}

#[cfg(not(unix))]
fn mode(_: &Metadata) -> String {
    "(unknown mode)".into()
}

/// The local directory listing uses decimal units with three significant
/// digits. The resolver's manifest listing separately uses binary units.
fn listing_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "kB", "MB", "GB", "TB", "PB", "EB"];
    let digits = bytes.checked_ilog10().unwrap_or_default();
    let unit = digits / 3;
    let magnitude = 1000u128.pow(unit);
    let scale = 10u128.pow(2 - digits % 3);
    let rounded = (u128::from(bytes) * scale + magnitude / 2) / magnitude;
    format!("{} {}", rounded as f64 / scale as f64, UNITS[unit as usize])
}

async fn listing(dir: &Path, relative: &str) -> io::Result<String> {
    let parts: Vec<_> = std::iter::once("home")
        .chain(relative.split('/').filter(|p| !p.is_empty()))
        .collect();
    let breadcrumbs = parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let depth = parts.len() - 1 - i;
            let link = if depth == 0 {
                ".".into()
            } else {
                "../".repeat(depth)
            };
            format!(r#"<a href="{link}">{}</a>"#, pages::escape(part))
        })
        .collect::<Vec<_>>()
        .join("/");
    let mut entries = vec![];
    if !relative.is_empty() {
        entries.push((
            "../".to_owned(),
            "..".to_owned(),
            fs::metadata(dir.join("..")).await?,
        ));
    }
    let mut files = fs::read_dir(dir).await?;
    while let Some(entry) = files.next_entry().await? {
        let mut name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // The directory can change while it is being listed.
        if let Ok(meta) = entry.metadata().await
            && (meta.is_file() || meta.is_dir())
        {
            if meta.is_dir() {
                name.push('/');
            }
            let link = format!("./{}", pages::href(&name));
            entries.push((name, link, meta));
        }
    }
    entries.sort_by_cached_key(|(name, _, _)| name.to_lowercase());
    let rows = entries.iter().map(|(name, link, meta)| {
        let size = if meta.is_file() { listing_size(meta.len()) } else { String::new() };
        format!(r#"<tr><td class="mode">{}</td><td class="size">{size}</td><td><a href="{link}">{}</a></td></tr>"#, mode(meta), pages::escape(name))
    }).collect::<String>();
    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="en"><head>
<meta charset="UTF-8"><meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>Deno File Server</title>
<style>
body {{background:#fafafa;color:rgba(0,0,0,.87);font:400 .875rem/1.43 Roboto,Helvetica,Arial,sans-serif}}
@media(prefers-color-scheme:dark){{body{{background:#292929;color:#fff}}thead{{color:#7f7f7f}}}}
@media(min-width:600px){{main{{max-width:960px}}body{{padding:0 24px}}}}
a {{color:#2196f3;text-decoration:none}} a:hover {{text-decoration:underline}}
thead {{text-align:left}} thead th {{padding-bottom:12px}} td {{padding:6px 36px 6px 0}}
.size {{text-align:right;padding:6px 12px 6px 24px}} .mode {{font-family:monospace}}
</style></head>
<body><main><h1>Index of {breadcrumbs}/</h1>
<table><thead><tr><th>Mode</th><th>Size</th><th>Name</th></tr></thead>{rows}</table>
</main></body></html>"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_sizes_match_the_local_preview() {
        for (bytes, expected) in [
            (0, "0 B"),
            (123, "123 B"),
            (1337, "1.34 kB"),
            (15500, "15.5 kB"),
            (123456789, "123 MB"),
            (u64::MAX, "18.4 EB"),
        ] {
            assert_eq!(listing_size(bytes), expected);
        }
    }

    #[test]
    fn errors_dont_expose_local_filesystem_details_or_invent_redirect_hosts() {
        let response = io_error(io::Error::other("sensitive filesystem details"));
        assert_eq!(response.status(), Status::INTERNAL_SERVER_ERROR);
        assert_eq!(
            redirect(&Uri::from_static("/docs"), &HeaderMap::new(), "/docs/").status(),
            Status::BAD_REQUEST
        );
    }

    #[cfg(unix)]
    #[test]
    fn listing_skips_a_file_removed_after_enumeration() {
        crate::gateway::tests::with_paused_worker(|release| async move {
            let dir = tempfile::tempdir().unwrap();
            let removed = dir.path().join("removed.html");
            std::fs::write(&removed, b"old").unwrap();
            std::fs::write(dir.path().join("kept.html"), b"new").unwrap();

            // Tokio reads the directory on the blocking worker. Queue the
            // removal next and only resume the listing after it finishes.
            // Unix obtains metadata separately for each directory entry.
            let page = listing(dir.path(), "");
            tokio::pin!(page);
            assert!(futures_util::poll!(&mut page).is_pending());
            let deletion = tokio::task::spawn_blocking(move || std::fs::remove_file(removed));
            release.send(()).unwrap();
            deletion.await.unwrap().unwrap();
            let html = page.await.unwrap();
            assert!(html.contains("kept.html"));
            assert!(!html.contains("removed.html"));
        });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn preview_never_opens_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("socket")).unwrap();
        let result = serve(dir.path(), &Uri::from_static("/socket"), &HeaderMap::new())
            .await
            .unwrap();
        assert_eq!(result.status(), Status::NOT_FOUND);
    }
}
