use super::{mock::MockRelay, *};
use rustic_applesauce::{
    EventTemplate,
    signers::{PrivateKeySigner, Signer},
};
use serde_json::json;

async fn signed(signer: &PrivateKeySigner, kind: u64, created_at: u64, tags: &[&[&str]]) -> Event {
    signer
        .sign_event(EventTemplate {
            kind,
            created_at,
            tags: tags
                .iter()
                .map(|tag| tag.iter().copied().map(String::from).collect())
                .collect(),
            content: String::new(),
        })
        .await
        .unwrap()
        .try_into()
        .unwrap()
}

fn frames(relay: &MockRelay, verb: &str) -> Vec<Value> {
    relay
        .frames()
        .into_iter()
        .filter(|frame| frame[0] == verb)
        .collect()
}

fn timestamps(events: &[Seen]) -> Vec<u64> {
    events.iter().map(|entry| entry.event.created_at).collect()
}

#[tokio::test]
async fn requests_verify_filter_and_retain_multiple_versions_with_exact_provenance() {
    let signer = PrivateKeySigner::new();
    let older = signed(&signer, 35128, 1, &[&["d", "site"]]).await;
    let latest = signed(&signer, 35128, 2, &[&["d", "site"]]).await;
    let wrong_author = signed(&PrivateKeySigner::new(), 35128, 3, &[&["d", "site"]]).await;
    let wrong_kind = signed(&signer, 15128, 3, &[&["d", "site"]]).await;
    let wrong_site = signed(&signer, 35128, 4, &[&["d", "other"]]).await;
    let mut forged = signed(&signer, 35128, 5, &[&["d", "site"]]).await;
    forged.content.push_str("edited");
    assert!(!verify(&forged));
    assert!(verify(&latest));

    let a = MockRelay::start(vec![
        older.clone(),
        latest.clone(),
        latest.clone(),
        wrong_author,
        wrong_kind,
        wrong_site,
        forged,
    ])
    .await;
    a.configure(|state| state.ignore_filter = true);
    let b = MockRelay::start(vec![latest.clone()]).await;
    let filter = json!({"authors": [latest.pubkey], "kinds":[35128], "#d":["site"]});
    let results = query(
        &[a.url(), b.url(), a.url().trim_end_matches('/').into()],
        filter.clone(),
    )
    .await
    .unwrap();
    let mut both = vec![a.url(), b.url()];
    both.sort_unstable();
    assert_eq!(
        results,
        vec![
            Seen {
                event: latest,
                relays: both
            },
            Seen {
                event: older,
                relays: a.relays()
            },
        ]
    );
    assert_eq!(frames(&a, "REQ").len(), 1);
    assert_eq!(frames(&b, "REQ").len(), 1);
    assert_eq!(cached(json!({})).await.unwrap(), results);
    b.replace(Vec::new());
    assert!(query(&b.relays(), filter.clone()).await.unwrap().is_empty());
    assert_eq!(b.configure(|state| state.connections), 1);
    assert_eq!(cached(filter.clone()).await.unwrap(), results);

    let _signer_pool = signer_pool().await.unwrap();
    close().await;
    close().await;
    assert!(cached(filter).await.unwrap().is_empty());
    close().await;
}

#[tokio::test]
async fn first_releases_an_unfinished_request_and_finite_requests_time_out() {
    let event = signed(&PrivateKeySigner::new(), 0, 7, &[]).await;
    let relay = MockRelay::start(vec![event.clone()]).await;
    relay.configure(|state| state.omit_eose = true);
    let filter = json!({"kinds":[0]});
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        first(&relay.relays(), filter.clone(), Duration::from_secs(10)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(result.event, event);
    relay.replace(Vec::new());
    let short = Duration::from_millis(40);
    let error = request(&relay.relays(), filter.clone(), short)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Unable to query"));
    assert!(!frames(&relay, "CLOSE").is_empty());
    assert!(
        request(&relay.relays(), filter.clone(), Duration::ZERO)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(first(&[], filter, short).await.unwrap().is_none());
    close().await;
}

#[tokio::test]
async fn malformed_empty_and_failed_queries_are_distinct() {
    let relay = MockRelay::start(Vec::new()).await;
    assert!(
        query(&relay.relays(), json!({"kinds":"invalid"}))
            .await
            .is_err()
    );
    assert!(
        query(&relay.relays(), json!({"authors":[]}))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(relay.frames().is_empty());
    assert!(
        query(&["file:///tmp/invalid".into()], json!({}))
            .await
            .is_err()
    );
    assert!(
        query(&["ws://user@localhost/".into()], json!({}))
            .await
            .is_err()
    );
    assert!(
        first(&relay.relays(), json!({}), Duration::from_secs(1))
            .await
            .unwrap()
            .is_none()
    );
    relay.configure(|state| state.closed = Some("blocked: disabled\x1b[2J".into()));
    assert!(query(&relay.relays(), json!({})).await.is_err());
    let other = MockRelay::start(Vec::new()).await;
    assert!(
        query(&[other.url(), relay.url()], json!({}))
            .await
            .unwrap()
            .is_empty()
    );
    close().await;
}

#[tokio::test]
async fn publishes_preserve_negative_acks_errors_and_completion_progress() {
    let event = signed(&PrivateKeySigner::new(), 15128, 123, &[]).await;
    let accepted = MockRelay::start(vec![]).await;
    let rejected = MockRelay::start(vec![]).await;
    rejected.reject("blocked: invalid\nmessage");
    let silent = MockRelay::start(vec![]).await;
    silent.configure(|inventory| inventory.omit_ack = true);
    let targets = vec![
        silent.url(),
        accepted.url(),
        rejected.url(),
        accepted.url(),
        "bad relay".into(),
    ];
    let mut progress = Vec::new();
    let receipts = publish_with_progress(&targets, &event, Duration::from_millis(500), |result| {
        progress.push(result.clone());
    })
    .await
    .unwrap();
    assert_eq!(progress.len(), 4);
    assert_eq!(receipts.len(), 4);
    assert_eq!(receipts[0].relay, silent.url());
    assert!(!receipts[0].ok);
    assert!(receipts[0].message.contains("timed out"));
    assert_eq!(
        receipts[1],
        Receipt {
            relay: accepted.url(),
            ok: true,
            message: "stored".into()
        }
    );
    assert_eq!(
        receipts[2],
        Receipt {
            relay: rejected.url(),
            ok: false,
            message: "blocked: invalidmessage".into()
        }
    );
    assert_eq!(receipts[3].relay, "bad relay");
    assert!(!receipts[3].ok);
    assert_eq!(
        accepted.published().as_slice(),
        std::slice::from_ref(&event)
    );
    assert_eq!(
        rejected.published().as_slice(),
        std::slice::from_ref(&event)
    );
    let aliases = [
        accepted.url(),
        accepted.url().trim_end_matches('/').to_owned(),
        rejected.url(),
    ];
    let published = publish(&aliases, &event).await.unwrap();
    assert_eq!(published, receipts[1..3]);
    assert!(!publish(&rejected.relays(), &event).await.unwrap()[0].ok);
    assert!(publish(&[], &event).await.unwrap().is_empty());
    assert!(
        publish(&accepted.relays(), &Event::default())
            .await
            .is_err()
    );
    assert_eq!(accepted.published().len(), 2);
    close().await;
}

async fn sites(signer: &PrivateKeySigner, count: u64) -> Vec<Event> {
    let mut events = Vec::new();
    for index in 1..=count {
        let name = format!("site-{index}");
        events.push(signed(signer, 35128, index, &[&["d", &name]]).await);
    }
    events
}

#[tokio::test]
async fn true_negentropy_only_fetches_missing_events_and_never_publishes() {
    let signer = PrivateKeySigner::new();
    let filter = json!({"authors": [signer.public_key()], "kinds":[35128]});
    // A burst larger than the default delivery buffers must be lossless, even
    // as nsyte verifies every event before admitting it to the shared store.
    const COUNT: usize = 2500;
    let events = sites(&signer, COUNT as u64).await;
    let relay = MockRelay::start(events.clone()).await;
    relay.configure(|inventory| {
        inventory.negentropy = true;
        inventory.cap = Some(100);
    });
    let preloaded = query(&relay.relays(), json!({"ids":[events[0].id]}))
        .await
        .unwrap();
    assert_eq!(preloaded.len(), 1);
    let mut progress = Vec::new();
    let result = sync_with_progress(&relay.relays(), filter.clone(), |done, total, loaded| {
        progress.push((done, total, loaded));
    })
    .await
    .unwrap();
    assert_eq!(result.len(), COUNT);
    assert_eq!(result.first().unwrap().event, events[COUNT - 1]);
    assert_eq!(result.last().unwrap().event, events[0]);
    assert_eq!(progress.last(), Some(&(1, 1, COUNT - 1)));
    assert!(result.iter().all(|seen| seen.relays == relay.relays()));
    let requests = frames(&relay, "REQ");
    assert_eq!(frames(&relay, "NEG-OPEN").len(), 1);
    assert!(requests.len() > (COUNT - 1).div_ceil(100));
    for request in &requests[1..] {
        let ids = request[2]["ids"].as_array().unwrap();
        assert!(ids.len() <= 100);
        assert!(ids.iter().all(|id| id != &events[0].id));
    }
    assert_eq!(sync(&relay.relays(), filter).await.unwrap(), result);
    assert_eq!(frames(&relay, "NEG-OPEN").len(), 2);
    assert_eq!(frames(&relay, "REQ").len(), requests.len());
    assert!(relay.published().is_empty());

    // A second relay can prove it has every local ID without transferring
    // any complete events. That still counts as a source of each event.
    let mirror = MockRelay::start(events).await;
    mirror.configure(|state| state.negentropy = true);
    let merged = sync(&mirror.relays(), json!({"kinds":[35128]}))
        .await
        .unwrap();
    let mut both = vec![relay.url(), mirror.url()];
    both.sort_unstable();
    assert_eq!(merged.len(), result.len());
    assert!(merged.iter().all(|seen| seen.relays == both));
    assert!(frames(&mirror, "REQ").is_empty());
    close().await;
}

#[tokio::test]
async fn negentropy_rejects_invalid_urls_and_honors_auth_refusals() {
    use rustic_applesauce::{
        loaders::{LoaderError, read},
        relay::NegentropyReadStore,
    };

    let Client { pool, store } = client().await.unwrap();
    let inventory = sync::Inventory(store.clone());
    assert!(inventory.as_writer().is_none());
    assert!(
        inventory
            .get_by_filters(&[Filter::default()])
            .await
            .unwrap()
            .is_empty()
    );
    let url = "file:///invalid";
    let expected = pool.relay(url).err().unwrap().to_string();
    let method = sync::options(pool, store).methods.sync.unwrap();
    let invalid = method(url.into(), Filter::default(), Default::default());
    let error = read(invalid).next().await.unwrap().unwrap_err();
    assert_eq!(error, LoaderError::Request(expected));

    let relay = MockRelay::start(vec![]).await;
    relay.configure(|state| {
        state.negentropy = true;
        state.neg_error = Some("auth-required: denied".into());
    });
    assert!(
        sync(&relay.relays(), json!({"kinds":[35128]}))
            .await
            .is_err()
    );
    assert_eq!(frames(&relay, "NEG-OPEN").len(), 1);
    assert!(frames(&relay, "REQ").is_empty());
    close().await;
}

#[tokio::test]
async fn unsupported_and_broken_negentropy_paginate_beyond_a_thousand_events() {
    let signer = PrivateKeySigner::new();
    const COUNT: u64 = 2500;
    let events = sites(&signer, COUNT).await;
    for advertised in [false, true] {
        let relay = MockRelay::start(events.clone()).await;
        relay.configure(|inventory| {
            inventory.negentropy = advertised;
            inventory.neg_error = Some("unsupported: sync unavailable".into());
            inventory.cap = Some(100);
        });
        let result = sync(&relay.relays(), json!({"kinds":[35128]}))
            .await
            .unwrap();
        assert_eq!(timestamps(&result), (1..=COUNT).rev().collect::<Vec<_>>());
        assert_eq!(frames(&relay, "NEG-OPEN").len(), usize::from(advertised));
        let requests = frames(&relay, "REQ");
        assert!(requests.len() >= COUNT.div_ceil(100) as usize);
        assert!(requests.iter().all(|req| req[2]["limit"] == 100));
        assert!(relay.published().is_empty());
        close().await;
    }
}

#[tokio::test]
async fn an_ambiguous_second_reports_partial_progress_and_keeps_older_history() {
    let signer = PrivateKeySigner::new();
    let mut events = vec![signed(&signer, 35128, 0, &[&["d", "first"]]).await];
    for id in ["a", "b", "c", "d"] {
        events.push(signed(&signer, 35128, 2, &[&["d", id]]).await);
    }
    let relay = MockRelay::start(events).await;
    relay.configure(|state| state.cap = Some(3));
    let mut progress = Vec::new();
    let result = sync_with_progress(
        &relay.relays(),
        json!({"kinds":[35128]}),
        |done, total, count| {
            progress.push((done, total, count));
        },
    )
    .await
    .unwrap();
    assert_eq!(timestamps(&result), [2, 2, 2, 0]);
    assert!(result[0].event.id < result[1].event.id);
    assert!(result[1].event.id < result[2].event.id);
    assert_eq!(progress.last(), Some(&(1, 1, 4)));
    assert!(frames(&relay, "NEG-OPEN").is_empty());
    assert!(
        frames(&relay, "REQ")
            .iter()
            .any(|frame| frame[2]["until"] == 1)
    );
    close().await;
}

#[tokio::test]
async fn sync_keeps_partial_success_but_cached_events_cannot_mask_total_failure() {
    let signer = PrivateKeySigner::new();
    let events = sites(&signer, 2).await;
    let filter = json!({"kinds":[35128]});
    let happy = MockRelay::start(events).await;
    let broken = MockRelay::start(vec![]).await;
    broken.configure(|state| state.closed = Some("auth-required: denied".into()));
    let mut progress = Vec::new();
    let result = sync_with_progress(
        &[happy.url(), broken.url()],
        filter.clone(),
        |done, total, count| {
            progress.push((done, total, count));
        },
    )
    .await
    .unwrap();
    assert_eq!(timestamps(&result), [2, 1]);
    assert_eq!(progress.last(), Some(&(2, 2, 2)));
    let error = sync(&broken.relays(), filter.clone()).await.unwrap_err();
    assert!(error.to_string().contains("Unable to sync"));
    assert!(sync(&[], filter).await.unwrap().is_empty());
    assert!(
        sync(&happy.relays(), json!({"kinds": [15128]}))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(sync(&["file:///invalid".into()], json!({})).await.is_err());
    close().await;
}

#[tokio::test]
async fn trusted_discovery_uses_outboxes_and_only_new_directly_hinted_relays() {
    let signer = PrivateKeySigner::new();
    let pubkey = signer.public_key();
    let config = MockRelay::start(vec![]).await;
    let outbox = MockRelay::start(vec![]).await;
    let hinted = MockRelay::start(vec![]).await;
    let excluded = MockRelay::start(vec![]).await;
    let relay_list = signed(
        &signer,
        10002,
        10,
        &[
            &["r", &outbox.url(), "write"],
            &["r", &excluded.url(), "read"],
        ],
    )
    .await;
    let first = signed(
        &signer,
        35128,
        12,
        &[
            &["d", "docs"],
            &["relay", &outbox.url()],
            &["relay", &hinted.url()],
            &["relay", hinted.url().trim_end_matches('/')],
            &["relay", "not a URL"],
        ],
    )
    .await;
    let second = signed(
        &signer,
        35128,
        22,
        &[&["d", "docs"], &["relay", &excluded.url()]],
    )
    .await;
    config.replace(vec![relay_list, first.clone()]);
    outbox.replace(vec![first]);
    hinted.replace(vec![second.clone()]);
    query(
        &config.relays(),
        json!({"authors":[pubkey],"kinds":[10002]}),
    )
    .await
    .unwrap();
    let result: Trusted = trusted(&config.relays(), &pubkey, Some("docs"))
        .await
        .unwrap();
    assert_eq!(result.relays, [config.url(), outbox.url(), hinted.url()]);
    assert_eq!(result.outboxes, outbox.relays());
    assert_eq!(result.manifest_relays, [outbox.url(), hinted.url()]);
    assert_eq!(
        result.manifest,
        Some(Seen {
            event: second,
            relays: hinted.relays()
        })
    );
    assert_eq!(frames(&config, "REQ").len(), 2);
    for relay in [&outbox, &hinted] {
        let requests = frames(relay, "REQ");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0][2],
            json!({
                "authors":[pubkey], "kinds":[35128], "#d":["docs"], "limit":1
            })
        );
    }
    assert!(excluded.frames().is_empty());
    close().await;
}

#[tokio::test]
async fn history_uses_hints_from_prior_versions_and_shares_sockets_with_latest_request() {
    let signer = PrivateKeySigner::new();
    let pubkey = signer.public_key();
    let primary = MockRelay::start(vec![]).await;
    let previous = MockRelay::start(vec![]).await;
    let first = signed(&signer, 15128, 10, &[&["relay", &previous.url()]]).await;
    let latest = signed(&signer, 15128, 20, &[&["relay", &primary.url()]]).await;
    let archived = signed(&signer, 15128, 30, &[]).await;
    primary.replace(vec![first.clone(), latest.clone()]);
    previous.replace(vec![first.clone(), archived.clone()]);
    let relays = primary.relays();
    let (active, history) = tokio::join!(
        manifest(&relays, &pubkey, None),
        manifests(&relays, &pubkey, None),
    );
    assert_eq!(active.unwrap().unwrap().event, latest);
    let history = history.unwrap();
    assert_eq!(timestamps(&history), [30, 20, 10]);
    assert_eq!(history[0].event, archived);
    assert_eq!(history[0].relays, previous.relays());
    assert_eq!(history[1].relays, primary.relays());
    assert_eq!(history[2].event, first);
    assert_eq!(history[2].relays.len(), 2);
    assert_eq!(primary.configure(|inventory| inventory.connections), 1);
    assert_eq!(previous.configure(|inventory| inventory.connections), 1);
    assert!(
        frames(&previous, "REQ")
            .iter()
            .all(|request| request[2]["limit"] != 1)
    );
    close().await;
}

#[tokio::test]
async fn root_lookup_keeps_newest_first_pass_and_handles_empty_or_failed_relays() {
    let signer = PrivateKeySigner::new();
    let pubkey = signer.public_key();
    let primary = MockRelay::start(vec![]).await;
    assert!(manifest(&[], &pubkey, None).await.unwrap().is_none());
    assert!(
        manifest(&primary.relays(), &pubkey, Some(""))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        manifests(&primary.relays(), &pubkey, None)
            .await
            .unwrap()
            .is_empty()
    );
    let other = MockRelay::start(vec![]).await;
    let first = signed(&signer, 15128, 20, &[&["relay", &other.url()]]).await;
    primary.replace(vec![first.clone()]);
    other.replace(vec![signed(&signer, 15128, 10, &[]).await]);
    assert_eq!(
        manifest(&primary.relays(), &pubkey, None)
            .await
            .unwrap()
            .unwrap()
            .event,
        first
    );
    other.configure(|state| state.closed = Some("blocked: disabled".into()));
    assert_eq!(
        manifest(&primary.relays(), &pubkey, None)
            .await
            .unwrap()
            .unwrap()
            .event,
        first
    );
    assert!(
        manifest(&other.relays(), &pubkey, None)
            .await
            .unwrap()
            .is_none()
    );
    let unrelated = signed(&signer, 15128, 40, &[]).await;
    primary.replace(vec![unrelated.clone()]);
    let result = trusted(&primary.relays(), &pubkey, None).await.unwrap();
    assert_eq!(result.manifest.unwrap().event, unrelated);
    assert!(result.manifest_relays.is_empty());
    assert_eq!(result.relays, primary.relays());
    close().await;
}

#[tokio::test]
async fn manifest_ties_use_descending_ids_in_latest_and_history() {
    let signer = PrivateKeySigner::new();
    let pubkey = signer.public_key();
    let a = signed(&signer, 15128, 5, &[&["title", "a"]]).await;
    let b = signed(&signer, 15128, 5, &[&["title", "b"]]).await;
    let left = MockRelay::start(vec![a.clone()]).await;
    let right = MockRelay::start(vec![b.clone()]).await;
    let relays = [left.url(), right.url()];
    let winner = a.id.max(b.id);
    assert_eq!(
        manifest(&relays, &pubkey, None)
            .await
            .unwrap()
            .unwrap()
            .event
            .id,
        winner
    );
    let history = manifests(&relays, &pubkey, None).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].event.id, winner);
    close().await;
}

#[test]
fn no_runtime_returns_errors_without_spawning_or_panicking() {
    use futures_util::FutureExt;
    let valid = json!({"kinds":[15128]});
    let relays = vec!["ws://127.0.0.1:0/".to_owned()];
    assert!(client().now_or_never().unwrap().is_err());
    assert!(signer_pool().now_or_never().unwrap().is_err());
    assert!(cached(valid.clone()).now_or_never().unwrap().is_err());
    assert!(
        first(&relays, valid.clone(), REQUEST_TIMEOUT)
            .now_or_never()
            .unwrap()
            .is_err()
    );
    assert!(sync(&relays, valid).now_or_never().unwrap().is_err());
    let event = signed(&PrivateKeySigner::new(), 15128, 1, &[])
        .now_or_never()
        .unwrap();
    assert!(publish(&relays, &event).now_or_never().unwrap().is_err());
    assert!(Session::start(PoolConfig::default().with_operation_capacity(0)).is_err());
    assert_eq!(close().now_or_never(), Some(()));
}

#[tokio::test]
async fn invalid_input_and_loader_termination_are_diagnosed() {
    use rustic_applesauce::{
        loaders::{LoaderError, SyncLoaderStatus, SyncRelayState, SyncRelayStatus, values},
        rx,
    };
    let relay = MockRelay::start(Vec::new()).await;
    let invalid = json!({"kinds":"invalid"});
    assert!(cached(invalid.clone()).await.is_err());
    assert!(
        first(&relay.relays(), invalid.clone(), REQUEST_TIMEOUT)
            .await
            .is_err()
    );
    assert!(sync(&relay.relays(), invalid).await.is_err());
    assert!(relay.frames().is_empty());

    let mut wire = WireEvent::from(&Event::default());
    wire.kind = 65536;
    assert!(timeline(&EventStore::new(), vec![wire]).is_err());
    let mut status = SyncLoaderStatus::default();
    status.relays.insert(
        relay.url(),
        SyncRelayStatus {
            state: SyncRelayState::Skipped,
            ..Default::default()
        },
    );
    let mut progress = Vec::new();
    let mut record = |completed, total, loaded| progress.push((completed, total, loaded));
    let result = sync::watch(values(vec![status.clone()]), &mut record).await;
    assert!(result.unwrap_err().to_string().contains("Unable to sync"));
    status.relays[0].state = SyncRelayState::Complete;
    status.loaded = 10;
    status.done = true;
    sync::watch(values(vec![status.clone()]), &mut record)
        .await
        .unwrap();
    let failed = rx::try_cold(move || {
        stream::iter([Ok(status.clone()), Err(LoaderError::Lagged { missed: 1 })])
    });
    let error = sync::watch(failed, &mut record).await.unwrap_err();
    assert_eq!(progress, [(1, 1, 0), (1, 1, 10), (1, 1, 10)]);
    assert_eq!(
        error.downcast_ref::<LoaderError>(),
        Some(&LoaderError::Lagged { missed: 1 })
    );
}

#[tokio::test]
async fn malformed_targets_never_turn_into_valid_destinations_during_display_formatting() {
    let source = MockRelay::start(vec![]).await;
    let event = signed(&PrivateKeySigner::new(), 15128, 12, &[]).await;
    let malformed = source.url().replace("127.0.", "127.\n0.");
    let credentials = source.url().replace("ws://", "ws://test:private@");
    let receipts = publish(&[malformed, credentials], &event).await.unwrap();
    assert_eq!(receipts.len(), 2);
    assert!(receipts.iter().all(|receipt| !receipt.ok));
    assert!(!receipts[0].relay.contains('\n'));
    assert_eq!(receipts[1].relay, "[redacted relay URL]");
    assert!(!receipts[1].message.contains("private"));
    assert_eq!(source.configure(|state| state.connections), 0);
    assert!(source.frames().is_empty());
    close().await;
}

#[tokio::test]
async fn bulk_responses_cannot_seed_unrequested_outboxes_or_other_sites() {
    let signer = PrivateKeySigner::new();
    let valid = signed(&signer, 35128, 1, &[&["d", "wanted"]]).await;
    let unrelated = signed(&signer, 35128, 2, &[&["d", "other"]]).await;
    let outbox = signed(&signer, 10002, 3, &[&["r", "ws://localhost:9999"]]).await;
    let mut forged = signed(&signer, 35128, 4, &[&["d", "wanted"]]).await;
    forged.content.push_str("edited");
    let filter = json!({"authors": [signer.public_key()], "kinds":[35128], "#d":["wanted"]});
    for negentropy in [false, true] {
        let relay = MockRelay::start(vec![
            valid.clone(),
            unrelated.clone(),
            outbox.clone(),
            forged.clone(),
        ])
        .await;
        relay.configure(|inventory| {
            inventory.negentropy = negentropy;
            inventory.ignore_filter = true;
        });
        let mut loaded = 0;
        let result = sync_with_progress(&relay.relays(), filter.clone(), |_, _, count| {
            loaded = count;
        })
        .await
        .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].event, valid);
        assert_eq!(
            loaded, 1,
            "incorrect progress with NIP-77 set to {negentropy}"
        );
        assert_eq!(cached(json!({})).await.unwrap(), result);
        close().await;
    }
}
