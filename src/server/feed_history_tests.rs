//! A ROOT event reader tells pruned history its filter would match from a
//! gap its type filter skipped, on `/events` pages and on the stream.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::{Cursor, FeedFrame, Params, scope_ok};
use crate::feed;

const OLD: &str = "2020-01-01T00:00:00Z";
const NEW: &str = "2026-12-01T00:00:00Z";
const CUTOFF: &str = "2026-07-01T00:00:00Z";
/// The relay's filter. `write.refused` stands in for `entity.lapsed`: both
/// are ROOT event types a writer appends with a chosen timestamp.
const KIND: &str = "write.refused";

fn handle() -> crate::SharedStore {
    Arc::new(super::super::handle::StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ))
}

/// Append one matching event stamped `ts`; return its offset.
fn matching(store: &crate::SharedStore, ts: &str) -> i64 {
    let s = store.lock();
    s.record_gate_refusal("policy", "test", 0, None, None, ts);
    s.latest_event_offset().unwrap()
}

/// Append unrelated events (`entity.added`, `predicate.new`) stamped `ts`.
fn unrelated(store: &crate::SharedStore, name: &str, ts: &str) {
    let mut s = store.lock();
    let d = quipu::store::Datum {
        entity: s.intern(name).unwrap(),
        attribute: s.intern("urn:test:value").unwrap(),
        value: quipu::Value::Int(1),
        valid_from: ts.into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    s.transact(&[d], ts, None, None).unwrap();
}

fn prune(store: &crate::SharedStore) {
    store.lock().prune_events(CUTOFF).unwrap();
}

/// The item's model: a cursor, then one pruned event (matching or not), then
/// a retained match. Returns `(store, since, kept)`.
fn model(pruned_matches: bool) -> (crate::SharedStore, i64, i64) {
    let store = handle();
    let since = matching(&store, OLD);
    if pruned_matches {
        matching(&store, OLD);
    } else {
        unrelated(&store, "urn:test:a", OLD);
    }
    let kept = matching(&store, NEW);
    prune(&store);
    (store, since, kept)
}

async fn page(store: &crate::SharedStore, q: Value) -> Value {
    let p = serde_json::from_value(q).unwrap();
    feed::events_get(State(store.clone()), HeaderMap::new(), Query(p))
        .await
        .unwrap()
        .0
}

fn cursor(store: &crate::SharedStore, since: i64, require_history: bool) -> Cursor {
    let params: Params =
        serde_json::from_value(json!({"types": KIND, "require_history": require_history})).unwrap();
    Cursor::open(store.clone(), since, params, false, None)
}

async fn frame(cursor: &mut Cursor) -> FeedFrame {
    tokio::time::timeout(std::time::Duration::from_secs(10), cursor.next_frame())
        .await
        .expect("stream waited instead of answering")
        .expect("stream ended")
}

fn offsets(page: &Value) -> Vec<i64> {
    page["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["offset"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn a_page_reports_a_pruned_match_but_not_a_filter_gap() {
    for (pruned_matches, lost) in [(true, true), (false, false)] {
        let (store, since, kept) = model(pruned_matches);
        let body = page(&store, json!({"since": since, "types": KIND})).await;
        // The retained rows are the same either way.
        assert_eq!(offsets(&body), [kept]);
        assert_eq!(body["history_lost"], json!(lost), "{body}");
        // Unfiltered, any pruned row after the cursor is lost history.
        let all = page(&store, json!({"since": since})).await;
        assert_eq!(all["history_lost"], json!(true), "{all}");
    }
}

#[tokio::test]
async fn without_a_prune_nothing_is_lost() {
    let store = handle();
    matching(&store, OLD);
    unrelated(&store, "urn:test:a", OLD);
    let body = page(&store, json!({"since": 0, "types": KIND})).await;
    assert_eq!(body["pruned_through"], json!(0));
    assert_eq!(body["history_lost"], json!(false));
}

#[tokio::test]
async fn the_stream_stops_on_a_pruned_match_and_crosses_a_filter_gap() {
    let (store, since, _) = model(true);
    let stop = frame(&mut cursor(&store, since, true)).await;
    assert_eq!(stop.event, "quipu.error");
    assert!(stop.data.starts_with("history lost"), "{}", stop.data);

    let (store, since, kept) = model(false);
    let next = frame(&mut cursor(&store, since, true)).await;
    assert_eq!((next.event, next.id), ("quipu.events", Some(kept)));
}

#[tokio::test]
async fn recover_retained_pages_before_resuming_strict_history() {
    for crosses_target in [false, true] {
        let store = handle();
        let since = matching(&store, OLD);
        let first = matching(&store, NEW);
        let second = matching(&store, NEW);
        let target = matching(&store, OLD);
        let beyond = crosses_target.then(|| matching(&store, NEW));
        prune(&store);

        let stop = frame(&mut cursor(&store, since, true)).await;
        assert_eq!(stop.event, "quipu.error");
        assert!(stop.data.contains(&format!("offset {target}")));

        let mut checkpoint = since;
        for expected in [Some(first), Some(second), beyond] {
            let params = json!({"since": checkpoint, "types": KIND, "limit": 1});
            let body = page(&store, params).await;
            assert_eq!(body["history_lost"], true);
            assert_eq!(body["pruned_through"], target);
            assert_eq!(offsets(&body), expected.as_slice());
            assert_eq!(body["next_offset"], expected.unwrap_or(checkpoint));
            checkpoint = body["next_offset"].as_i64().unwrap();
        }

        let next = matching(&store, NEW);
        let resumed = frame(&mut cursor(&store, checkpoint.max(target), true)).await;
        assert_eq!((resumed.event, resumed.id), ("quipu.events", Some(next)));
    }
}

#[tokio::test]
async fn an_existing_reader_is_served_as_before() {
    let (store, since, kept) = model(true);
    let next = frame(&mut cursor(&store, since, false)).await;
    assert_eq!((next.event, next.id), ("quipu.events", Some(kept)));
    let body: Value = serde_json::from_str(&next.data).unwrap();
    assert_eq!(body["history_lost"], json!(true));
}

#[tokio::test]
async fn an_empty_retained_log_still_stops_the_stream() {
    let store = handle();
    matching(&store, OLD);
    matching(&store, OLD);
    prune(&store);
    assert_eq!(store.read().latest_event_offset().unwrap(), 0);
    let stop = frame(&mut cursor(&store, 0, true)).await;
    assert_eq!(stop.event, "quipu.error");
}

/// A prune lands between two catch-up pages and deletes a match the stream
/// has not delivered yet; a reconnect from the old checkpoint stops again,
/// and one past the pruned range proceeds.
#[tokio::test]
async fn a_prune_during_catch_up_stops_and_reconnect_is_consistent() {
    let store = handle();
    let first = matching(&store, OLD);
    let second = matching(&store, OLD);
    let kept = matching(&store, NEW);
    let mut stream = cursor(&store, 0, true);
    let delivered = frame(&mut stream).await;
    assert_eq!(delivered.id, Some(first));
    prune(&store);
    let stop = frame(&mut stream).await;
    assert_eq!(stop.event, "quipu.error", "{}", stop.data);
    assert!(
        stop.data.contains(&format!("offset {second}")),
        "{}",
        stop.data
    );

    let again = frame(&mut cursor(&store, first, true)).await;
    assert_eq!(again.event, "quipu.error");
    let resumed = frame(&mut cursor(&store, second, true)).await;
    assert_eq!((resumed.event, resumed.id), ("quipu.events", Some(kept)));
}

#[test]
fn require_history_is_for_the_root_event_stream_only() {
    let p = |v: Value| -> Params { serde_json::from_value(v).unwrap() };
    assert!(scope_ok(&p(json!({"require_history": true})), false));
    assert!(!scope_ok(&p(json!({"require_history": true})), true));
    assert!(!scope_ok(
        &p(json!({"require_history": true, "graph": "urn:g"})),
        false
    ));
}
