//! A local Blossom store that checks signed authorization against the actual data.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use nostr::{Event, Timestamp};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, task::JoinHandle};

use super::relay::pubkey;

pub fn hash(data: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(data))
}

#[derive(Default)]
pub struct Store {
    pub blobs: HashMap<String, Vec<u8>>,
    pub requests: Vec<(Method, String)>,
    pub auth: Vec<Value>,
    pub forbidden: HashSet<String>,
}

type Shared = Arc<Mutex<Store>>;

pub struct Blossom {
    pub url: String,
    pub state: Shared,
    task: JoinHandle<()>,
}

impl Blossom {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Shared::default();
        let app = Router::new().fallback(serve).with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self { url, state, task }
    }

    pub fn seed(&self, bytes: &[u8]) -> String {
        let id = hash(bytes);
        self.state
            .lock()
            .unwrap()
            .blobs
            .insert(id.clone(), bytes.to_vec());
        id
    }

    pub fn calls(&self, method: Method) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|(verb, _)| verb == method)
            .map(|(_, id)| id.clone())
            .collect()
    }
}

impl Drop for Blossom {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn authorization(headers: &HeaderMap, action: &str, hash: &str) -> Option<Value> {
    let encoded = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Nostr ")?;
    let bytes = STANDARD.decode(encoded).ok()?;
    let event: Event = serde_json::from_slice(&bytes).ok()?;
    event.verify().ok()?;
    let value = json!(event);
    let tags = value["tags"].as_array()?;
    let expires: u64 = tags.iter().find(|t| t[0] == "expiration")?[1]
        .as_str()?
        .parse()
        .ok()?;
    (value["kind"] == 24242
        && value["pubkey"] == pubkey()
        && expires > Timestamp::now().as_secs()
        && tags.contains(&json!(["t", action]))
        && tags.contains(&json!(["x", hash])))
    .then_some(value)
}

async fn serve(
    State(state): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    data: Bytes,
) -> Response {
    let mut store = state.lock().unwrap();
    let path = uri.path().trim_start_matches('/');
    let id = if method == Method::PUT && path == "upload" {
        hash(&data)
    } else {
        path.to_owned()
    };
    store.requests.push((method.clone(), id.clone()));
    if method == Method::PUT || method == Method::DELETE {
        let action = if method == Method::DELETE {
            "delete"
        } else {
            "upload"
        };
        let Some(token) = authorization(&headers, action, &id) else {
            return (StatusCode::UNAUTHORIZED, "invalid authorization").into_response();
        };
        store.auth.push(token);
        if store.forbidden.contains(&id) {
            return (StatusCode::FORBIDDEN, "blocked by fixture").into_response();
        }
    }
    match method {
        Method::PUT if path == "upload" => {
            store.blobs.insert(id.clone(), data.to_vec());
            Json(json!({
                "url": format!("http://{}/{id}", headers[header::HOST].to_str().unwrap()),
                "sha256": id,
                "size": data.len(),
                "type": headers[header::CONTENT_TYPE].to_str().unwrap(),
                "uploaded": Timestamp::now().as_secs()
            }))
            .into_response()
        }
        Method::GET | Method::HEAD if path.is_empty() => "Blossom".into_response(),
        Method::GET | Method::HEAD => match store.blobs.get(&id) {
            Some(bytes) => (
                [(header::CONTENT_TYPE, "application/octet-stream")],
                bytes.clone(),
            )
                .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        Method::DELETE if store.blobs.remove(&id).is_some() => {
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
