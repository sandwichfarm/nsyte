//! NIP-05 lookup and normalization of the public identifiers accepted by the CLI.

use crate::ui::Logger;
use anyhow::{Result, bail};
use regex::Regex;
use reqwest::RequestBuilder;
use rustic_applesauce::helpers::{is_hex_key, normalize_to_pubkey};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_TTL: Duration = Duration::from_secs(300);
type Cache = Mutex<HashMap<String, (Instant, String)>>;
type Request<'a> = &'a (dyn Fn(&str) -> RequestBuilder + Sync);
static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

/// Accept `user@domain.tld`, `@domain.tld` and `domain.tld`. Only the latter two
/// are shorthand for the root name. Case matters when indexing the names map.
fn parts(input: &str) -> Option<(&str, &str)> {
    static IDENTIFIER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)^(?:[a-z0-9._-]*@)?[a-z0-9.-]+\.[a-z]{2,}$").unwrap());
    if !IDENTIFIER.is_match(input) {
        return None;
    }
    let (name, domain) = input.split_once('@').unwrap_or(("_", input));
    Some((if name.is_empty() { "_" } else { name }, domain))
}

async fn lookup(name: &str, domain: &str, cache: &Cache, request: Request<'_>) -> Option<String> {
    let log = Logger::new("nip05");
    let key = format!("{name}@{domain}");
    let cached = {
        let mut entries = cache.lock().unwrap();
        entries.retain(|_, (created, _)| created.elapsed() < CACHE_TTL);
        entries.get(&key).cloned()
    };
    if let Some((_, pubkey)) = cached {
        log.debug(format!("Using cached NIP-05 result for {key}"));
        return Some(pubkey);
    }

    // The identifier grammar only permits unreserved URL characters in names.
    let url = format!("https://{domain}/.well-known/nostr.json?name={name}");
    log.debug(format!("Fetching NIP-05 data from: {url}"));
    let response = request(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        log.debug(format!(
            "NIP-05 fetch failed with status {}: {url}",
            response.status().as_u16()
        ));
        return None;
    }
    let body = response.json::<Value>().await.ok()?;
    let pubkey = body.get("names")?.get(name)?.as_str()?;
    if !is_hex_key(pubkey) {
        return None;
    }
    let pubkey = pubkey.to_ascii_lowercase();
    log.debug(format!(
        "Successfully resolved NIP-05 {key} to {}...",
        &pubkey[..8]
    ));
    cache
        .lock()
        .unwrap()
        .insert(key, (Instant::now(), pubkey.clone()));
    Some(pubkey)
}

/// Convert hex, NIP-19 and NIP-05 identifiers to a lowercase public key.
/// Local identifiers always resolve without a network request.
pub async fn identifier(input: &str) -> Result<String> {
    resolve(input, &CACHE, &request).await
}

fn request(url: &str) -> RequestBuilder {
    crate::http().get(url).timeout(LOOKUP_TIMEOUT)
}

async fn resolve(input: &str, cache: &Cache, request: Request<'_>) -> Result<String> {
    if input.is_empty() {
        bail!("Invalid pubkey input: empty or not a string");
    }
    let input = input.trim();
    if let Some(pubkey) = normalize_to_pubkey(input) {
        Logger::new("nip05").debug(format!(
            "Normalized pubkey from npub/hex: {}...",
            &pubkey[..8]
        ));
        return Ok(pubkey);
    }

    if let Some((name, domain)) = parts(input) {
        Logger::new("nip05").debug(format!(
            "Attempting NIP-05 resolution for: {input} (normalized to: {name}@{domain})"
        ));
        if let Some(pubkey) = lookup(name, domain, cache, request).await {
            return Ok(pubkey);
        }
        bail!(
            "Failed to resolve NIP-05 identifier: {input}\n\
             Please check:\n  - The identifier is correct (e.g., \"name@domain.com\", \"@domain.com\", or \"domain.com\")\n  - The domain's .well-known/nostr.json is accessible\n  - Your internet connection is working"
        );
    }

    // A malformed signing secret or a URL can accidentally end up in --pubkey.
    let lower = input.to_ascii_lowercase();
    let shown = if ["nsec1", "nbunksec1", "bunker://", "nostrconnect://"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || crate::config::has_url_credentials(input)
    {
        "[redacted]".to_owned()
    } else if input.contains("://") {
        crate::ui::display_url(input)
    } else {
        crate::ui::safe_text(input)
    };
    bail!(
        "Invalid pubkey format: {shown}\n\
         Expected one of:\n  - npub (e.g., \"npub1...\")\n  - hex (64-character hex string)\n  - NIP-05 identifier (e.g., \"name@domain.com\", \"@domain.com\", or \"domain.com\")"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::tests::PUBKEY;
    use axum::{
        Router,
        extract::Query,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::get,
    };
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::net::TcpListener;

    #[test]
    fn nip05_addresses_preserve_name_case_and_expand_root_shortcuts() {
        for input in ["example.com", "@example.com", "_@example.com"] {
            assert_eq!(parts(input), Some(("_", "example.com")));
        }
        for (name, domain) in [
            ("User", "example.COM"),
            ("user.name", "sub.example.com"),
            ("user-name_1", "example.co.uk"),
        ] {
            assert_eq!(parts(&format!("{name}@{domain}")), Some((name, domain)));
        }
        for invalid in [
            "invalid",
            "user@",
            "user@com",
            "npub1...",
            "@",
            "@.com",
            "domain.",
            "alice@a.b",
            "x@192.0.2.1",
            "a@a@domain.com",
            "a+b@domain.com",
            "x@example.com/path",
            "x@host.com:443",
            "bad?name@domain.com",
            "x@例子.com",
            "https://example.com",
        ] {
            assert_eq!(parts(invalid), None, "{invalid}");
        }
        let request = request("https://example.test/").build().unwrap();
        assert_eq!(request.timeout(), Some(&Duration::from_secs(5)));
    }

    #[tokio::test]
    async fn lookup_normalizes_caches_and_expires_successes_only() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let router = Router::new().route("/.well-known/nostr.json", get(
            move |headers: HeaderMap, Query(query): Query<HashMap<String,String>>| {
                let counter = counter.clone();
                async move {
                    assert_eq!(headers["accept"], "application/json");
                    counter.fetch_add(1, Ordering::SeqCst);
                    let name = &query["name"];
                    match name.as_str() {
                        "http" => StatusCode::NOT_FOUND.into_response(),
                        "json" => "not JSON".into_response(),
                        "missing" => axum::Json(json!({"names":{"other": PUBKEY}})).into_response(),
                        "numeric" => axum::Json(json!({"names":{"numeric":123}})).into_response(),
                        "invalid" => axum::Json(json!({"names":{"invalid":"z".repeat(64)}})).into_response(),
                        "short" => axum::Json(json!({"names":{"short":"aabb"}})).into_response(),
                        "nonames" => axum::Json(json!({})).into_response(),
                        "timeout" => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            axum::Json(json!({"names":{"timeout":PUBKEY}})).into_response()
                        }
                        _ => axum::Json(json!({"names":{name: PUBKEY.to_ascii_uppercase()}, "relays":{PUBKEY:["wss://example.test"]}})).into_response(),
                    }
                }
            },
        ));
        let (shutdown, stop) = tokio::sync::oneshot::channel();
        let service = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async { stop.await.unwrap() })
                .await
                .unwrap()
        });
        let cache = Cache::default();
        let local = |url: &str| {
            let suffix = url
                .strip_prefix("https://example.test/.well-known/nostr.json?name=")
                .unwrap();
            request(&format!(
                "http://{host}/.well-known/nostr.json?name={suffix}"
            ))
        };
        for input in [" example.test ", "@example.test", "_@example.test"] {
            assert_eq!(resolve(input, &cache, &local).await.unwrap(), PUBKEY);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            resolve("Alice@example.test", &cache, &local).await.unwrap(),
            PUBKEY
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // Advance only the fixture's age so no wall-clock wait or global time change is needed.
        cache.lock().unwrap().get_mut("_@example.test").unwrap().0 -= CACHE_TTL;
        assert_eq!(
            resolve("@example.test", &cache, &local).await.unwrap(),
            PUBKEY
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        for name in [
            "http", "json", "nonames", "missing", "numeric", "invalid", "short", "missing",
        ] {
            let input = format!("{name}@example.test");
            let err = resolve(&input, &cache, &local)
                .await
                .unwrap_err()
                .to_string();
            assert!(err.starts_with(&format!(
                "Failed to resolve NIP-05 identifier: {input}\nPlease check:"
            )));
            assert!(err.contains("The domain's .well-known/nostr.json is accessible"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 11);
        assert!(
            resolve("timeout@example.test", &cache, &|url| local(url)
                .timeout(Duration::from_millis(50)))
            .await
            .is_err()
        );
        assert_eq!(cache.lock().unwrap().len(), 2);
        assert_eq!(
            resolve("timeout@example.test", &cache, &local)
                .await
                .unwrap(),
            PUBKEY
        );
        shutdown.send(()).unwrap();
        service.await.unwrap();
    }
}
