//! Receive-only NIP-77 sync with relay-cap-aware, inclusive REQ pagination.

use std::sync::Arc;

use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use rustic_applesauce::{
    Event, EventStore, Filter,
    loaders::{
        Load, LoaderAuthError, LoaderError, SyncIncomplete, SyncLoadRequest, SyncLoaderOptions,
        SyncLoaderStatus, SyncReceiveFilter, SyncRelayState, SyncResult, create_sync_loader, read,
    },
    relay::{NegentropyReadStore, PooledRelayError, RelaySyncOptions, SyncMessage, WebSocketPool},
    rx::{self, ObservableExt},
    store::{StoreError, SyncPair},
};
use serde_json::Value;

use super::{
    Client, Logger, Seen, client, display_relay, no_auth, parse_filter, safe_text, timeline,
};

const FAILURE: &str = "Unable to sync events from any relay. Check your relay URLs and connection.";

/// NIP-77 needs the local inventory, but a writable inventory would admit
/// received events before we can check them against the user's filter.
pub(super) struct Inventory(pub(super) EventStore);

#[async_trait::async_trait]
impl NegentropyReadStore for Inventory {
    async fn get_by_filters(&self, filters: &[Filter]) -> Result<Vec<Event>, StoreError> {
        self.0.try_get_by_filters(filters)
    }

    async fn get_sync_pairs(&self, filters: &[Filter]) -> Result<Vec<SyncPair>, StoreError> {
        self.0.try_get_sync_pairs(filters)
    }

    async fn mark_shared(&self, ids: &[&str], relay: &str) -> Result<(), StoreError> {
        self.0.mark_shared(ids, relay).await
    }
}

/// Treat a relay's REQ and NEG-OPEN results as untrusted, even when their
/// signatures are valid. Only the loader may write to the shared event store.
pub(super) fn options(pool: WebSocketPool, store: EventStore) -> SyncLoaderOptions {
    let mut options = SyncLoaderOptions::new(pool.clone(), store.clone());
    let request = options.methods.request;
    options.methods.request = Arc::new(move |url, filters, settings| {
        request(url, filters.clone(), settings)
            .filter(move |event| filters.iter().any(|filter| filter.matches(event)))
            .into_cloneable_boxed()
    });
    options.methods.sync = Some(Arc::new(move |url, filter, settings| {
        let relay = match pool.relay(&url) {
            Ok(relay) => relay,
            Err(error) => {
                return rx::try_cold(move || {
                    stream::iter([Err(LoaderError::Request(error.to_string()))])
                });
            }
        };
        let settings = RelaySyncOptions {
            auth: settings.auth,
            batch_size: settings.batch_size.unwrap_or(500),
            receive_filter: settings.receive_filter,
            ..Default::default()
        };
        let operation = relay.sync(Inventory(store.clone()), filter.clone(), settings);
        rx::from_operation(operation)
            .filter_map(move |message| match message {
                SyncMessage::Received { from, event } if filter.matches(&event) => {
                    Some(SyncResult::Received { from, event })
                }
                _ => None,
            })
            .map_err(|error| match error {
                PooledRelayError::Relay(inner) if inner.is_terminal_auth() => {
                    LoaderError::Authentication(LoaderAuthError::Relay(Arc::new(inner)))
                }
                other => LoaderError::Request(other.to_string()),
            })
            .into_cloneable_boxed()
    }));
    options
}

/// Synchronize a full timeline, retaining cached and superseded versions.
pub async fn sync(relays: &[String], filter: Value) -> Result<Vec<Seen>> {
    sync_with_progress(relays, filter, |_, _, _| {}).await
}

/// Report settled relays, total relays and unique transferred events as the
/// reactive loader's status changes. Dropping this future cancels the load.
pub async fn sync_with_progress(
    relays: &[String],
    filter: Value,
    progress: impl FnMut(usize, usize, usize),
) -> Result<Vec<Seen>> {
    if relays.is_empty() {
        return Ok(Vec::new());
    }
    let filter = parse_filter(filter)?;
    let Client { pool, store } = client().await?;
    let loader = create_sync_loader(options(pool, store.clone()));
    let mut request = SyncLoadRequest::new(relays.to_vec(), filter.clone());
    request.method_options.auth = no_auth();
    request.method_options.receive_filter = Some(SyncReceiveFilter::Sync);
    let run = loader.load(request);

    // Either view keeps both halves of the loader hot. The store verifies
    // events and records sources before each status update, and is configured
    // to retain every version, even if they arrive newest-first.
    watch(run.status, progress)
        .await
        .and_then(|()| timeline(&store, store.get_timeline(&[filter])))
}

pub(super) async fn watch(
    statuses: Load<SyncLoaderStatus>,
    mut progress: impl FnMut(usize, usize, usize),
) -> Result<()> {
    let mut statuses = read(statuses);
    let mut status = SyncLoaderStatus::default();
    while let Some(update) = statuses.next().await {
        status = update?;
        let completed = status
            .relays
            .values()
            .filter(|relay| {
                matches!(
                    relay.state,
                    SyncRelayState::Complete
                        | SyncRelayState::Incomplete
                        | SyncRelayState::Error
                        | SyncRelayState::Skipped
                )
            })
            .count();
        progress(completed, status.relays.len(), status.loaded);
    }
    ensure!(report(&status), FAILURE);
    Ok(())
}

fn report(status: &SyncLoaderStatus) -> bool {
    let log = Logger::new("event-sync");
    let mut success = false;
    for outcome in status.relays.values() {
        let url = display_relay(&outcome.relay);
        match outcome.state {
            SyncRelayState::Error => {
                let reason = outcome
                    .error
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                log.warn(format!(
                    "Could not finish syncing {url}: {}",
                    safe_text(&reason)
                ));
            }
            SyncRelayState::Incomplete => {
                success = true;
                let suffix = outcome
                    .incomplete
                    .map(|SyncIncomplete::Boundary { timestamp }| {
                        format!(" at timestamp {timestamp}")
                    })
                    .unwrap_or_default();
                log.warn(format!(
                    "Partial sync from {url}: pagination could not retrieve all events{suffix}."
                ));
            }
            SyncRelayState::Complete => {
                success = true;
                if let Some(reason) = &outcome.fallback_reason {
                    log.debug(format!(
                        "Using paginated requests for {url}: {}",
                        safe_text(&reason.to_string())
                    ));
                }
            }
            _ => {}
        }
    }
    success
}
