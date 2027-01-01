//! What one reader can make the server hold: every feed read over HTTP, at the
//! limits the server runs with.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use quipu::store::changes::{Capture, PAGE_MAX_ROWS};
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};
use serde_json::{Value as Json, json};

use super::*;
use crate::feed_stream::{chunk_transaction, feed_hub::Hub};

const T: &str = "2026-10-24T00:00:00Z";

/// `rows` distinct facts carrying `value`. They share 250 entities, because a
/// test store commits every new name on its own.
pub(crate) fn facts(store: &Store, tag: &str, rows: usize, value: &str) -> Vec<Datum> {
    let attribute = store.intern("urn:p:title").unwrap();
    let entities: Vec<i64> = (0..rows.min(250))
        .map(|i| store.intern(&format!("urn:{tag}:{i}")).unwrap())
        .collect();
    (0..rows)
        .map(|i| Datum {
            entity: entities[i % 250],
            attribute,
            value: Value::Str(format!("{value} {}", i / 250)),
            valid_from: T.into(),
            valid_to: None,
            op: Op::Assert,
        })
        .collect()
}

/// One transaction of [`facts`].
fn bulk(shared: &SharedStore, tag: &str, rows: usize, value: &str) -> i64 {
    let mut store = shared.lock();
    let datums = facts(&store, tag, rows, value);
    store.transact(&datums, T, Some("loader"), None).unwrap()
}

fn pooled() -> (tempfile::TempDir, SharedStore) {
    let (dir, handle) = crate::tests::pooled_handle(1);
    (dir, Arc::new(handle))
}

async fn get(shared: &SharedStore, p: Json) -> Response {
    changes_get(
        State(shared.clone()),
        HeaderMap::new(),
        Query(serde_json::from_value(p).unwrap()),
    )
    .await
    .unwrap()
}

async fn text(response: Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// A bulk load of ordinary transactions and one larger than any page: a
/// consumer written before pages had a budget applies all of it. It knows only
/// `next_tx` and the watermark.
#[tokio::test]
async fn a_replica_behind_a_bulk_load_catches_up_page_by_page() {
    let (_dir, shared) = pooled();
    let half = PAGE_MAX_ROWS / 2 + 1;
    for tag in ["a", "b"] {
        bulk(&shared, tag, half, "v");
    }
    let big = bulk(&shared, "big", PAGE_MAX_ROWS + 1, "v");
    let last = bulk(&shared, "c", 1, "v");

    let mut replica = Store::open_in_memory().unwrap();
    let mut applier = quipu::applier::Applier::open(&replica).unwrap();
    let (mut cursor, mut sizes) = (0, Vec::new());
    while cursor < last {
        let p = json!({"since": cursor, "limit": 200, "capture": "old_and_new_values"});
        let body = text(get(&shared, p).await).await;
        applier
            .apply_frame(&mut replica, "quipu.changes", &body, 0)
            .unwrap();
        let page: Json = serde_json::from_str(&body).unwrap();
        let next = page["next_tx"].as_i64().unwrap();
        assert!(next > cursor);
        cursor = next;
        assert_eq!(applier.progress().unwrap().source_tx, cursor);
        sizes.push((cursor, page["records"].as_array().unwrap().len()));
    }
    // One transaction per page although 200 were asked for: two do not fit.
    let counts: Vec<usize> = sizes.iter().map(|(_, n)| *n).collect();
    assert_eq!(counts, [half, half, PAGE_MAX_ROWS + 1, 1]);
    assert_eq!(sizes[2].0, big);
    let facts = |store: &Store| {
        let page = store.changes_after(0, 1_000, Capture::NewValues, None);
        page.unwrap().records.len()
    };
    assert_eq!(facts(&replica), facts(&shared.read()));
}

/// The body of an oversized transaction is, byte for byte, the page that used
/// to be built whole.
#[tokio::test]
async fn an_oversized_transaction_is_the_same_page_sent_in_pieces() {
    let (_dir, shared) = pooled();
    bulk(&shared, "big", PAGE_MAX_ROWS + 1, "v \"records\":[] é");
    for capture in [Capture::NewValues, Capture::NewRow] {
        let whole = shared.read().changes_after(0, 1, capture, None).unwrap();
        let whole = whole.to_json();
        let name = whole["capture"].as_str().unwrap();
        let response = get(&shared, json!({"limit": 5, "capture": name})).await;
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        let mut chunks = response.into_body().into_data_stream();
        let mut sent = Vec::new();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.unwrap();
            assert!(chunk.len() < 2 << 20, "{}", chunk.len());
            sent.extend_from_slice(&chunk);
        }
        assert!(sent == whole.to_string().into_bytes(), "{name}");
    }
}

/// Between two pieces the server holds no pooled connection, so a slow client
/// cannot starve the other readers of a pool of one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_stops_reading_holds_no_connection() {
    let (_dir, shared) = pooled();
    bulk(&shared, "big", PAGE_MAX_ROWS + 1, "v");
    let mut slow = get(&shared, json!({})).await.into_body().into_data_stream();
    slow.next().await.unwrap().unwrap();
    slow.next().await.unwrap().unwrap();
    let other = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking({
            let shared = shared.clone();
            move || shared.readers.conns[0].try_lock().is_some()
        }),
    );
    assert!(
        other.await.unwrap().unwrap(),
        "the connection is still held"
    );
}

/// A transaction that cannot be finished breaks the body off. It never ends as
/// well-formed JSON, whose `next_tx` a consumer would save.
#[tokio::test]
async fn a_body_that_cannot_be_finished_breaks_off() {
    let (_dir, shared) = pooled();
    bulk(&shared, "big", PAGE_MAX_ROWS + 1, "v");
    let mut body = get(&shared, json!({})).await.into_body().into_data_stream();
    let mut sent = Vec::new();
    for _ in 0..2 {
        sent.extend_from_slice(&body.next().await.unwrap().unwrap());
    }
    shared.lock().mint_log_epoch("test").unwrap();
    assert!(body.next().await.unwrap().is_err());
    assert!(body.next().await.is_none());
    assert!(serde_json::from_slice::<Json>(&sent).is_err());
}

type Frame = (String, Option<String>, String);

/// The stream's first `n` frames, as `(event, id, data)`.
async fn frames(shared: &SharedStore, since: i64, until: &str) -> Vec<Frame> {
    let uri = format!("/changes/stream?since={since}");
    let request = axum::http::Request::get(uri).body(Body::empty()).unwrap();
    let app = crate::feed_stream::routes().with_state(shared.clone());
    let response = tower::ServiceExt::oneshot(app, request).await.unwrap();
    let mut body = response.into_body().into_data_stream();
    let (mut text, mut out) = (String::new(), Vec::new());
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(60), body.next()).await;
        text.push_str(std::str::from_utf8(&chunk.unwrap().unwrap().unwrap()).unwrap());
        while let Some((event, rest)) = text.split_once("\n\n") {
            let field = |name: &str| {
                let mut lines = event.lines();
                lines.find_map(|l| l.strip_prefix(name)?.strip_prefix(": ").map(String::from))
            };
            if let (Some(name), Some(data)) = (field("event"), field("data")) {
                out.push((name, field("id"), data));
            }
            text = rest.to_string();
            if out.last().is_some_and(|f| f.0 == until) {
                return out;
            }
        }
    }
}

/// The stream sends an oversized transaction without holding it, in the very
/// frames it sent when it did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversized_transaction_streams_in_unchanged_frames() {
    let (_dir, shared) = pooled();
    let value = "x".repeat(200);
    let big = bulk(&shared, "big", PAGE_MAX_ROWS + 1, &value);
    let after = bulk(&shared, "after", 1, "v");
    let page = shared
        .read()
        .changes_after(0, 1, Capture::OldAndNewValues, None)
        .unwrap()
        .to_json();
    let whole: Vec<Frame> = chunk_transaction(&page, big)
        .unwrap()
        .into_iter()
        .map(|f| (f.event.to_string(), f.id.map(|id| id.to_string()), f.data))
        .collect();
    assert!(whole.len() > 4, "several parts: {}", whole.len());
    let mut sent = frames(&shared, 0, "quipu.changes").await;
    let next = sent.pop().unwrap();
    assert_eq!(next.1, Some(after.to_string()));
    assert!(
        sent == whole,
        "{} frames, {} before",
        sent.len(),
        whole.len()
    );
}

/// The shared reader never holds an oversized transaction for everyone: it
/// starts its ring after it, and a live subscriber still receives it, whole
/// and once, followed by the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_subscriber_receives_an_oversized_commit() {
    let (_dir, shared) = pooled();
    let first = bulk(&shared, "first", 1, "v");
    let hub = Hub::of(&shared);
    crate::feed_stream::feed_hub::tests::settled(&shared, &hub).await;
    let reader = {
        let shared = shared.clone();
        tokio::spawn(async move { frames(&shared, first, "quipu.changes").await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let big = bulk(&shared, "big", PAGE_MAX_ROWS + 1, "v");
    crate::feed_stream::feed_hub::tests::settled(&shared, &hub).await;
    let after = bulk(&shared, "after", 1, "v");
    let sent = reader.await.unwrap();
    let ids: Vec<&str> = sent.iter().filter_map(|f| f.1.as_deref()).collect();
    assert_eq!(ids, [big.to_string(), after.to_string()]);
    let records: usize = sent
        .iter()
        .filter(|f| f.0 == "quipu.changes.part")
        .map(|f| {
            let part: Json = serde_json::from_str(&f.2).unwrap();
            part["records"].as_array().unwrap().len()
        })
        .sum();
    assert_eq!(records, PAGE_MAX_ROWS + 1);
}

/// `GET /events` is limited by COUNT: at most 10,000 events whatever is asked
/// for. It has no byte limit, but the entity and edge events of a write carry
/// IRIs, so the literal values of a bulk load do not reach it.
#[tokio::test]
async fn events_are_limited_by_count_and_leave_out_a_loads_values() {
    let (_dir, shared) = pooled();
    {
        // One edge event for each fact that links two entities.
        let mut store = shared.lock();
        let targets: Vec<i64> = (0..50)
            .map(|i| store.intern(&format!("urn:target:{i}")).unwrap())
            .collect();
        let mut edges = facts(&store, "many", 10_050, "v");
        for (i, edge) in edges.iter_mut().enumerate() {
            edge.value = Value::Ref(targets[i / 250]);
        }
        store.transact(&edges, T, None, None).unwrap();
    }
    bulk(&shared, "wide", 20, &"x".repeat(1 << 20));
    let read = |since: i64| {
        let p = json!({"since": since, "limit": 1_000_000});
        let p = serde_json::from_value(p).unwrap();
        crate::feed::events_get(State(shared.clone()), HeaderMap::new(), Query(p))
    };
    let first = read(0).await.unwrap().0;
    assert_eq!(first["events"].as_array().unwrap().len(), 10_000);
    let next = first["next_offset"].as_i64().unwrap();
    assert_eq!(first["events"][9_999]["offset"], next);
    let rest = read(next).await.unwrap().0;
    assert_eq!(rest["lag"], 0);
    let text = rest.to_string();
    assert!(text.contains("urn:wide:19"));
    assert!(text.len() < 1 << 20, "20 MiB of values: {}", text.len());
}
