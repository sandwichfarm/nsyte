//! Loopback NIP-01/11/77 relay used by command and transport tests.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, stream};
use negentropy::{Negentropy, NegentropyStorageVector};
use rustic_applesauce::{
    Event as WireEvent, Filter, compare_events_newest_first, relay::build_storage_vector,
    store::SyncPair,
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

use crate::Event;

type Shared = Arc<Mutex<Inventory>>;
type Peer = Negentropy<'static, NegentropyStorageVector>;

#[derive(Default)]
pub(super) struct Inventory {
    events: Vec<WireEvent>,
    frames: Vec<Value>,
    reject: Option<String>,
    pub connections: usize,
    pub cap: Option<usize>,
    pub negentropy: bool,
    pub neg_error: Option<String>,
    pub closed: Option<String>,
    pub omit_eose: bool,
    pub omit_ack: bool,
    pub ignore_filter: bool,
}

/// A self-contained, signed-event fixture. Publishing records the wire event
/// without mutating inventory, so callers can model delayed replication.
pub struct MockRelay {
    url: String,
    state: Shared,
    task: JoinHandle<std::io::Result<()>>,
}

impl MockRelay {
    pub async fn start(events: Vec<Event>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let state = Shared::default();
        let app = Router::new()
            .route("/", get(upgrade))
            .with_state(state.clone());
        let task = tokio::spawn(axum::serve(listener, app).into_future());
        let relay = Self { url, state, task };
        relay.replace(events);
        relay
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    pub fn relays(&self) -> Vec<String> {
        vec![self.url()]
    }

    pub fn frames(&self) -> Vec<Value> {
        self.state.lock().unwrap().frames.clone()
    }

    pub fn published(&self) -> Vec<Event> {
        self.frames()
            .into_iter()
            .filter(|frame| frame[0] == "EVENT")
            .map(|frame| serde_json::from_value(frame[1].clone()).unwrap())
            .collect()
    }

    pub fn reject(&self, message: &str) {
        self.configure(|inventory| inventory.reject = Some(message.into()));
    }

    pub fn replace(&self, events: Vec<Event>) {
        self.configure(move |inventory| {
            inventory.events = events.iter().map(WireEvent::from).collect();
            inventory
                .events
                .sort_unstable_by(compare_events_newest_first);
        });
    }

    pub(super) fn configure<T>(&self, update: impl FnOnce(&mut Inventory) -> T) -> T {
        update(&mut self.state.lock().unwrap())
    }
}

impl Drop for MockRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn upgrade(
    State(state): State<Shared>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    match upgrade {
        Ok(upgrade) => {
            state.lock().unwrap().connections += 1;
            upgrade.on_upgrade(|socket| serve(socket, state))
        }
        Err(_) => {
            let inventory = state.lock().unwrap();
            let supported = if inventory.negentropy {
                vec![1, 77]
            } else {
                vec![1]
            };
            Json(json!({
                "supported_nips": supported,
                "limitation": { "max_limit": inventory.cap },
            }))
            .into_response()
        }
    }
}

async fn serve(mut socket: WebSocket, state: Shared) {
    let mut peers = HashMap::new();
    let mut connected = true;
    while connected && let Some(Ok(Message::Text(text))) = socket.recv().await {
        let frame: Value = serde_json::from_str(&text).unwrap();
        let replies = {
            let mut inventory = state.lock().unwrap();
            inventory.frames.push(frame.clone());
            inventory.replies(&frame, &mut peers)
        };
        let mut batch = stream::iter(
            replies
                .into_iter()
                .map(|reply| Ok(Message::Text(reply.to_string().into()))),
        );
        connected = socket.send_all(&mut batch).await.is_ok();
    }
}

impl Inventory {
    fn replies(&self, frame: &Value, peers: &mut HashMap<String, Peer>) -> Vec<Value> {
        let id = frame[1].as_str().unwrap_or_default();
        match frame[0].as_str().unwrap() {
            "EVENT" if !self.omit_ack => vec![json!([
                "OK",
                frame[1]["id"],
                self.reject.is_none(),
                self.reject.as_deref().unwrap_or("stored")
            ])],
            "REQ" => {
                if let Some(reason) = &self.closed {
                    return vec![json!(["CLOSED", id, reason])];
                }
                let filter: Filter = serde_json::from_value(frame[2].clone()).unwrap();
                let limit = filter
                    .limit
                    .into_iter()
                    .chain(self.cap)
                    .min()
                    .unwrap_or(usize::MAX);
                let mut replies: Vec<_> = self
                    .events
                    .iter()
                    .filter(|event| self.ignore_filter || filter.matches(*event))
                    .take(limit)
                    .map(|event| json!(["EVENT", id, event]))
                    .collect();
                if !self.omit_eose {
                    replies.push(json!(["EOSE", id]));
                }
                replies
            }
            "NEG-OPEN" | "NEG-MSG" => {
                if let Some(message) = &self.neg_error {
                    return vec![json!(["NEG-ERR", id, message])];
                }
                if frame[0] == "NEG-OPEN" {
                    let filter: Filter = serde_json::from_value(frame[2].clone()).unwrap();
                    let pairs: Vec<_> = self
                        .events
                        .iter()
                        .filter(|event| self.ignore_filter || filter.matches(*event))
                        .map(|event| SyncPair {
                            id: event.id.clone(),
                            created_at: event.created_at,
                        })
                        .collect();
                    let storage = build_storage_vector(&pairs).unwrap();
                    peers.insert(id.into(), Negentropy::owned(storage, 4096).unwrap());
                }
                let hex = frame.as_array().unwrap().last().unwrap().as_str().unwrap();
                let reply = peers
                    .get_mut(id)
                    .unwrap()
                    .reconcile(&hex::decode(hex).unwrap())
                    .unwrap();
                vec![json!(["NEG-MSG", id, hex::encode(reply)])]
            }
            "NEG-CLOSE" => {
                peers.remove(id);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

#[tokio::test]
async fn relay_ends_the_connection_when_a_reply_exceeds_the_write_buffer() {
    use futures_util::StreamExt;
    use tokio_tungstenite::{connect_async, tungstenite::Message as Frame};

    // Keep the first EOSE small enough to send. A full-size subscription ID
    // then forces a real WebSocket write error without a TCP disconnect race.
    let state = Shared::default();
    let app = Router::new()
        .route(
            "/",
            get(
                |State(state): State<Shared>, upgrade: WebSocketUpgrade| async move {
                    upgrade
                        .write_buffer_size(0)
                        .max_write_buffer_size(64)
                        .on_upgrade(move |socket| serve(socket, state))
                },
            ),
        )
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, app).into_future());
    let (mut client, _) = connect_async(url).await.unwrap();
    let small = json!(["REQ", "first", {}]);
    let large = json!(["REQ", "x".repeat(64), {}]);
    client.send(Frame::text(small.to_string())).await.unwrap();
    assert_eq!(
        client.next().await.unwrap().unwrap(),
        Frame::text(json!(["EOSE", "first"]).to_string())
    );
    client.send(Frame::text(large.to_string())).await.unwrap();
    let closed = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
        .await
        .unwrap();
    assert!(matches!(
        closed,
        None | Some(Err(_)) | Some(Ok(Frame::Close(_)))
    ));
    assert_eq!(state.lock().unwrap().frames, [small, large]);
    server.abort();
}
