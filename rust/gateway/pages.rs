//! HTML produced by the gateway. All profile and manifest fields are untrusted.
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde_json::Value;

use super::Site;
use crate::{FileEntry, resolve, ui};

pub(super) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

pub(super) fn href(path: &str) -> String {
    const UNSAFE: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'%')
        .add(b'<')
        .add(b'>')
        .add(b'?')
        .add(b'\\')
        .add(b'`')
        .add(b'{')
        .add(b'}');
    escape(&utf8_percent_encode(path, UNSAFE).to_string())
}

pub(super) fn size(bytes: u64) -> String {
    ui::size(bytes).replace(".0 ", " ")
}

pub(super) fn status(site: &Site, profile: Option<&Value>, loading: bool) -> String {
    let name = escape(
        &profile
            .and_then(resolve::profile_name)
            .unwrap_or_else(|| ui::truncate_hash(&site.npub())),
    );
    let picture = profile
        .and_then(|p| rustic_applesauce::helpers::get_profile_picture(p, None))
        .map(|url| {
            let url = escape(&url);
            format!(r#"<div class="profile-pic"><img src="{url}" alt="{name}" onerror="this.style.display='none'"></div>"#)
        }).unwrap_or_default();
    let (label, suffix) = if site.name.is_empty() {
        ("root site".to_owned(), String::new())
    } else {
        let id = escape(&site.name);
        (format!("\"{id}\""), format!(" ({id})"))
    };
    let (title, width, prefix, icon, content) = if loading {
        (
            format!("Loading {name}'s nsite..."),
            400,
            "Loading ",
            "",
            r#"<div class="loader"></div>
    <div class="status">
      Connecting to nostr relays...<br>
      This will only take a moment.
    </div>"#,
        )
    } else {
        (
            format!("{name}'s nsite - No Content"),
            500,
            "",
            r#"<div class="icon">📭</div>"#,
            r#"<div class="message">
      This nsite exists but currently has no content.<br>
      Files may be added in the future.
    </div>"#,
        )
    };
    let key = escape(&site.pubkey);
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>{title}</title>
  <style>
    * {{ margin: 0; padding: 0; box-sizing: border-box; }}
    body {{
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
      display: flex;
      align-items: center;
      justify-content: center;
      height: 100vh;
      background: #fafafa;
      color: #333;
    }}
    .container {{ text-align: center; max-width: {width}px; padding: 2rem; }}
    h1 {{ font-size: 1.5rem; font-weight: 400; margin-bottom: 1rem; color: #555; }}
    .npub {{ font-family: monospace; font-size: 0.875rem; color: #999; word-break: break-all; margin-bottom: 2rem; }}
    .loader {{
      width: 40px; height: 40px; margin: 0 auto 2rem; border: 3px solid #e0e0e0;
      border-top-color: #666; border-radius: 50%; animation: spin 1s linear infinite;
    }}
    @keyframes spin {{ to {{ transform: rotate(360deg); }} }}
    .status {{ font-size: 0.875rem; color: #666; line-height: 1.5; }}
    .message {{ font-size: 1rem; color: #666; line-height: 1.6; margin-bottom: 1rem; }}
    .icon {{ font-size: 3rem; margin-bottom: 1rem; opacity: 0.5; }}
    .profile-pic {{
      width: 64px; height: 64px; border-radius: 50%; margin: 0 auto 1rem;
      background: #e0e0e0; overflow: hidden;
    }}
    .profile-pic img {{ width: 100%; height: 100%; object-fit: cover; }}
  </style>
</head>
<body>
  <div class="container">
    {picture}
    {icon}
    <h1>{prefix}{name}'s {label}</h1>
    <div class="npub">{key}{suffix}</div>
    {content}
  </div>
</body>
</html>"#
    )
}

pub(super) fn listing(site: &Site, files: &[FileEntry]) -> String {
    let mut title = format!("nsite: {}", escape(&site.pubkey));
    if !site.name.is_empty() {
        title.push_str(&format!(" ({})", escape(&site.name)));
    }
    let entries = files
        .iter()
        .map(|file| {
            let bytes = if file.size == 0 {
                "unknown".to_owned()
            } else {
                size(file.size)
            };
            let url = href(file.path.trim_start_matches('/'));
            format!(
                r#"<li><a href="/{url}">{}</a> ({bytes})</li>"#,
                escape(&file.path)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let count = files.len();
    let total = size(files.iter().fold(0u64, |sum, f| sum.saturating_add(f.size)));
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>{title}</title>
  <style>
    body {{ font-family: system-ui, sans-serif; max-width: 800px; margin: 2rem auto; padding: 0 1rem; }}
    h1 {{ color: #333; }}
    ul {{ list-style: none; padding: 0; }}
    li {{ padding: 0.5rem 0; border-bottom: 1px solid #eee; }}
    a {{ color: #0066cc; text-decoration: none; }}
    a:hover {{ text-decoration: underline; }}
    .info {{ background: #f0f0f0; padding: 1rem; border-radius: 4px; margin-bottom: 2rem; }}
  </style>
</head>
<body>
  <h1>{title}</h1>
  <div class="info">
    <strong>Files:</strong> {count}<br>
    <strong>Total size:</strong> {total}
  </div>
  <ul>
    {entries}
  </ul>
</body>
</html>"#
    )
}

pub(super) fn not_found(path: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html>
<head>
  <title>404 - Not Found</title>
  <style>
    body {{ font-family: system-ui, sans-serif; text-align: center; padding: 50px; }}
    h1 {{ color: #666; }}
    p {{ color: #999; }}
    code {{ background: #f0f0f0; padding: 2px 6px; border-radius: 3px; }}
  </style>
</head>
<body>
  <h1>404 - Not Found</h1>
  <p>The requested file <code>{}</code> was not found.</p>
  <p style="font-size: 0.9em;">This nsite does not have a custom 404.html page.</p>
</body>
</html>"#,
        escape(path)
    )
}

pub(super) fn inject(bytes: &[u8], site: &Site, path: &str) -> String {
    // JSON string escaping alone still permits a literal </script>.
    let path = Value::String(path.to_owned())
        .to_string()
        .replace('<', "\\u003c");
    let npub = site.npub();
    let script = format!(
        r#"
<script>
(function() {{
  const currentPath = {path};
  const npub = "{npub}";
  const startTime = Date.now();

  function checkForUpdates() {{
    fetch('/_nsyte/check-updates?path=' + encodeURIComponent(currentPath) + '&since=' + startTime)
      .then(r => r.json())
      .then(data => {{
        if (data.hasUpdate) {{
          console.log('Page update detected, refreshing...');
          location.reload();
        }}
      }})
      .catch(err => console.error('Update check failed:', err));
  }}

  // Check for updates every 5 seconds
  setInterval(checkForUpdates, 5000);
}})();
</script>"#
    );
    let mut html = String::from_utf8_lossy(bytes).into_owned();
    let at = html
        .find("</body>")
        .or_else(|| html.find("</html>"))
        .unwrap_or(html.len());
    html.insert_str(at, &script);
    html
}
