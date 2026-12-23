//! Shared, demand-driven Nostr connections and verified in-memory event history.
//!
//! Finite lookups only return events delivered by that request. Bulk sync also
//! reads the store because NIP-77 peers only transfer IDs the client lacks.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::{Arc, LazyLock},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, stream};
use rustic_applesauce::{
    Event as WireEvent, EventStore, Filter, compare_events_newest_first,
    helpers::{merge_relay_sets, normalize_relay_url},
    relay::{
        AuthRequirement, PoolConfig, PoolDriverError, RelayAuthOptions, RelayIdentity,
        RelayIdentityError, RelayPublishOptions, RequestEvent, RetryPolicy, WebSocketPool,
        WebSocketRelayFactory,
    },
    signers::{NostrPool, verify_event},
    store::EventStoreOptions,
    transport::ConnectionConfig,
};
use serde_json::Value;
use tokio::{
    runtime::{Handle, Id},
    sync::Mutex,
    task::JoinHandle,
};

use crate::{Event, ui::Logger};

mod discovery;
mod sync;
pub use discovery::{Trusted, manifest, manifests, trusted};
pub use sync::{sync, sync_with_progress};

#[cfg(test)]
pub(crate) mod mock;
#[cfg(test)]
mod tests;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(15);
// A single NIP-77 round can transfer four concurrent 500-event batches plus
// connection transitions. Both the socket and the pooled operation buffer
// must absorb the burst while the store verifies signatures.
const RELAY_CAPACITY: usize = 4096;

/// A verified event and the relays on which that exact event ID was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub event: Event,
    pub relays: Vec<String>,
}

/// The terminal outcome from one relay for one signed event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub relay: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone)]
struct Client {
    pool: WebSocketPool,
    store: EventStore,
}

struct Session {
    client: Client,
    driver: JoinHandle<Result<(), PoolDriverError>>,
}

// A Tokio driver cannot outlive its runtime. Separate runtimes (e.g. concurrent
// commands embedded in a host) must never borrow each other's sockets or cache.
static SESSIONS: LazyLock<Mutex<HashMap<Id, Session>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl Session {
    fn start(config: PoolConfig) -> Result<Self> {
        let (pool, driver) = WebSocketPool::new(WebSocketRelayFactory, config)?;
        let store = EventStore::with_options(EventStoreOptions {
            keep_old_versions: true,
            ..Default::default()
        });
        Ok(Self {
            client: Client { pool, store },
            driver: tokio::spawn(driver),
        })
    }
}

async fn client() -> Result<Client> {
    let id = Handle::try_current()?.id();
    let mut sessions = SESSIONS.lock().await;
    sessions.retain(|_, session| !session.driver.is_finished());
    match sessions.entry(id) {
        Entry::Occupied(session) => Ok(session.get().client.clone()),
        Entry::Vacant(slot) => {
            let config = PoolConfig::default()
                .with_operation_capacity(RELAY_CAPACITY)
                .with_connection_config(ConnectionConfig {
                    event_capacity: RELAY_CAPACITY,
                    ..Default::default()
                });
            Session::start(config).map(|session| slot.insert(session).client.clone())
        }
    }
}

/// Use the same connection and reply-subscription lifecycle for NIP-46.
pub(crate) async fn signer_pool() -> Result<Arc<dyn NostrPool>> {
    Ok(Arc::new(client().await?.pool))
}

/// Drop the current runtime's cache, close all sockets, and drain their driver.
pub async fn close() {
    let Ok(handle) = Handle::try_current() else {
        return;
    };
    let session = SESSIONS.lock().await.remove(&handle.id());
    if let Some(session) = session {
        session.client.pool.shutdown();
        let _ = session.driver.await;
    }
}

/// Check the canonical event ID and signature, including events read from disk.
pub fn verify(event: &Event) -> bool {
    verify_event(&event.into())
}

fn parse_filter(value: Value) -> Result<Filter> {
    serde_json::from_value(value).context("Invalid Nostr filter")
}

fn safe_text(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

fn display_relay(url: &str) -> String {
    if RelayIdentity::try_new(url) == Err(RelayIdentityError::Credentials) {
        "[redacted relay URL]".into()
    } else {
        safe_text(url)
    }
}

fn timeline(store: &EventStore, mut events: Vec<WireEvent>) -> Result<Vec<Seen>> {
    events.sort_unstable_by(compare_events_newest_first);
    events
        .into_iter()
        .map(|event| {
            let mut relays = store.get_seen_relays(&event.id);
            relays.sort_unstable();
            Ok(Seen {
                event: event.try_into()?,
                relays,
            })
        })
        .collect()
}

/// Return only matching events already verified by the shared store.
pub async fn cached(filter: Value) -> Result<Vec<Seen>> {
    let filter = parse_filter(filter)?;
    let store = client().await?.store;
    timeline(&store, store.get_timeline(&[filter]))
}

/// Query exactly the supplied relays, without discovery or historical paging.
pub async fn query(relays: &[String], filter: Value) -> Result<Vec<Seen>> {
    request(relays, filter, REQUEST_TIMEOUT).await
}

/// Perform a finite NIP-01 request per relay with a caller-provided deadline.
pub async fn request(relays: &[String], filter: Value, timeout: Duration) -> Result<Vec<Seen>> {
    fetch(relays, parse_filter(filter)?, timeout, false).await
}

/// Resolve metadata as soon as the first verified matching event arrives.
pub async fn first(relays: &[String], filter: Value, timeout: Duration) -> Result<Option<Seen>> {
    Ok(fetch(relays, parse_filter(filter)?, timeout, true)
        .await?
        .into_iter()
        .next())
}

async fn fetch(
    relays: &[String],
    filter: Filter,
    timeout: Duration,
    first_only: bool,
) -> Result<Vec<Seen>> {
    if relays.is_empty()
        || timeout.is_zero()
        || rustic_applesauce::event::is_never_matching_filter(&filter)
    {
        return Ok(Vec::new());
    }
    let Client { pool, store } = client().await?;
    let log = Logger::new("nostr");
    // Preserve each source before deduplicating. A group-level LRU could drop
    // a second delivery before the store has recorded its relay.
    let mut requests = stream::SelectAll::new();
    for url in merge_relay_sets(relays) {
        let Ok(relay) = pool.relay(&url) else {
            continue;
        };
        requests.push(
            relay
                .request_with_timeout(vec![filter.clone()], timeout)
                .activate()
                .map(move |item| (url.clone(), item)),
        );
    }
    let mut events = HashMap::new();
    let mut completed = false;
    while let Some((url, result)) = requests.next().await {
        match result {
            Ok(RequestEvent::Event(event)) => {
                if filter.matches(&event)
                    && let Some(event) = store.add_from(event, &url)
                {
                    events.insert(event.id.clone(), event);
                    if first_only {
                        break;
                    }
                }
            }
            Ok(RequestEvent::Eose) => completed = true,
            Ok(RequestEvent::Closed { message }) => {
                log.debug(format!("Request closed by {url}: {}", safe_text(&message)));
            }
            Err(error) => log.debug(format!("Request failed on {url}: {error:?}")),
        }
    }
    ensure!(
        completed || !events.is_empty(),
        "Unable to query any relay. Check your relay URLs and connection."
    );
    timeline(&store, events.into_values().collect())
}

fn no_auth() -> RelayAuthOptions {
    RelayAuthOptions {
        wait_for_auth: AuthRequirement::Disabled,
        ..Default::default()
    }
}

/// Publish one event and retain both positive and negative acknowledgements.
pub async fn publish(relays: &[String], event: &Event) -> Result<Vec<Receipt>> {
    let log = Logger::new("nostr");
    if !relays.is_empty() {
        log.debug(format!("Publishing 1 events to {} relays", relays.len()));
    }
    let receipts = publish_with_progress(relays, event, PUBLISH_TIMEOUT, |_| {}).await?;
    let accepted = receipts
        .iter()
        .filter(|r| r.ok)
        .map(|r| r.relay.as_str())
        .collect::<Vec<_>>();
    if receipts.is_empty() {
        log.error("No relays provided for publishing");
    } else if accepted.is_empty() {
        log.error("Failed to publish 1 events");
    } else {
        log.debug(format!(
            "Published event {:.8}... to {}",
            event.id,
            accepted.join(", ")
        ));
        log.info(format!(
            "Successfully published to {} relays",
            accepted.len()
        ));
    }
    Ok(receipts)
}

/// Report each receipt immediately and return results in configured relay order.
pub async fn publish_with_progress(
    relays: &[String],
    event: &Event,
    timeout: Duration,
    mut progress: impl FnMut(&Receipt),
) -> Result<Vec<Receipt>> {
    if relays.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(verify(event), "Invalid signed Nostr event");
    let pool = client().await?.pool;
    let mut targets = HashSet::new();
    let mut pending = stream::FuturesUnordered::new();
    for (index, input) in relays.iter().enumerate() {
        let target = normalize_relay_url(input);
        // Keep invalid targets as failed receipts. Never turn display-safe
        // text back into a network destination.
        let label = target.as_deref().unwrap_or(input).to_owned();
        if !targets.insert(label.clone()) {
            continue;
        }
        let pool = &pool;
        pending.push(async move {
            let (ok, message) = match target {
                Ok(url) => publish_one(pool, &url, event, timeout)
                    .await
                    .unwrap_or_else(|error| (false, error.to_string())),
                Err(error) => (false, error.to_string()),
            };
            (
                index,
                Receipt {
                    relay: display_relay(&label),
                    ok,
                    message: safe_text(&message),
                },
            )
        });
    }
    let mut receipts = Vec::new();
    while let Some((index, receipt)) = pending.next().await {
        progress(&receipt);
        receipts.push((index, receipt));
    }
    receipts.sort_unstable_by_key(|(index, _)| *index);
    Ok(receipts.into_iter().map(|(_, receipt)| receipt).collect())
}

async fn publish_one(
    pool: &WebSocketPool,
    url: &str,
    event: &Event,
    timeout: Duration,
) -> Result<(bool, String)> {
    let relay = pool.relay(url)?;
    let options = RelayPublishOptions {
        auth: no_auth(),
        retries: RetryPolicy {
            retries: 1,
            ..Default::default()
        },
        timeout: Some(timeout),
        ..Default::default()
    };
    relay
        .publish_with_options(event.into(), options)
        .activate()
        .next()
        .await
        .transpose()?
        .context("Relay closed before acknowledgement")
        .map(|ack| (ack.accepted, ack.message))
}
