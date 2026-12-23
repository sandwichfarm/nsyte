//! A loopback NIP-01 relay for CLI and terminal integration tests.
//! Each client sees publications from earlier CLI processes in the same test.
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use nostr::{Event, EventBuilder, Filter, Keys, Kind, Tag, Timestamp};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

// Public test vector. Never read a test signing key from the user's environment.
pub const SEC: &str = "1111111111111111111111111111111111111111111111111111111111111111";

pub fn pubkey() -> String {
    Keys::parse(SEC).unwrap().public_key().to_hex()
}

pub fn sign(kind: u16, created_at: u64, tags: Value, content: &str) -> Value {
    let tags: Vec<Tag> = serde_json::from_value(tags).unwrap();
    let event = EventBuilder::new(Kind::from(kind), content)
        .custom_created_at(Timestamp::from(created_at))
        .tags(tags)
        .sign_with_keys(&Keys::parse(SEC).unwrap())
        .unwrap();
    json!(event)
}

#[derive(Default)]
pub struct Inventory {
    pub events: Vec<Event>,
    pub frames: Vec<Value>,
    pub published: Vec<Value>,
    pub reject: Option<String>,
}

type Shared = Arc<Mutex<Inventory>>;

pub struct Relay {
    pub url: String,
    pub state: Shared,
    task: JoinHandle<()>,
}

impl Relay {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let state = Shared::default();
        let router = Router::new()
            .route("/", get(handshake))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self { url, state, task }
    }

    pub fn seed(&self, event: Value) {
        let event: Event = serde_json::from_value(event).unwrap();
        self.state.lock().unwrap().events.push(event);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const PAGE_SIZE: usize = 100;

async fn handshake(
    State(state): State<Shared>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    match upgrade {
        Ok(ws) => ws.on_upgrade(|socket| serve(socket, state)),
        Err(_) => Json(json!({
            "name": "nsyte test relay",
            "supported_nips": [1, 77],
            "limitation": { "max_limit": PAGE_SIZE }
        }))
        .into_response(),
    }
}

async fn serve(mut socket: WebSocket, state: Shared) {
    while let Some(Ok(message)) = socket.recv().await {
        let Message::Text(payload) = message else {
            continue;
        };
        let request: Value = serde_json::from_str(&payload).unwrap();
        let replies = state.lock().unwrap().handle(request);
        for reply in replies {
            if socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

impl Inventory {
    fn handle(&mut self, request: Value) -> Vec<Value> {
        self.frames.push(request.clone());
        let id = &request[1];
        match request[0].as_str().unwrap() {
            "NEG-OPEN" => vec![json!(["NEG-ERR", id, "unsupported: sync unavailable"])],
            "REQ" => {
                let mut replies = Vec::new();
                for filter in &request.as_array().unwrap()[2..] {
                    let filter: Filter = serde_json::from_value(filter.clone()).unwrap();
                    let mut matching: Vec<_> = self
                        .events
                        .iter()
                        .filter(|event| filter.match_event(event, Default::default()))
                        .collect();
                    matching.sort_unstable_by_key(|event| std::cmp::Reverse(event.created_at));
                    replies.extend(
                        matching
                            .into_iter()
                            .take(filter.limit.unwrap_or(PAGE_SIZE).min(PAGE_SIZE))
                            .map(|event| json!(["EVENT", id, event])),
                    );
                }
                replies.push(json!(["EOSE", id]));
                replies
            }
            "EVENT" => {
                let event: Event = serde_json::from_value(request[1].clone()).unwrap();
                if let Err(error) = event.verify() {
                    return vec![json!(["OK", event.id, false, format!("invalid: {error}")])];
                }
                if let Some(reason) = &self.reject {
                    return vec![json!(["OK", event.id, false, reason])];
                }
                let response = json!(["OK", event.id, true, ""]);
                if event.kind.as_u16() == 5 {
                    self.events.retain(|stored| !deleted_by(stored, &event));
                }
                self.published.push(request[1].clone());
                self.events.push(event);
                vec![response]
            }
            _ => Vec::new(),
        }
    }
}

/// Model a relay that honors NIP-09 and keeps historical versions until deletion.
fn deleted_by(stored: &Event, deletion: &Event) -> bool {
    if stored.pubkey != deletion.pubkey || stored.created_at > deletion.created_at {
        return false;
    }
    let address = format!(
        "{}:{}:{}",
        stored.kind.as_u16(),
        stored.pubkey,
        stored.tags.identifier().unwrap_or_default()
    );
    deletion.tags.iter().any(|tag| match tag.as_slice() {
        [kind, value, ..] if kind == "e" => value == &stored.id.to_hex(),
        [kind, value, ..] if kind == "a" => value == &address,
        _ => false,
    })
}
