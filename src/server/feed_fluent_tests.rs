//! The fluent-value feed: a `sum` fluent's increments each send the new value,
//! an append that leaves the projection unchanged sends nothing, a resumed
//! subscription neither loses nor repeats a change, a graph-scoped caller is
//! admitted only to its granted graph and loses a revoked grant before its
//! next frame, commits to other graphs cost no fluent read, and the WebSocket
//! serves it beside an unchanged change feed.
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use quipu::fluent::Scalar;
use quipu::fluent::transport::AppendRequest;
use quipu::store::Store;
use quipu::transaction_auth::{Identity, with_identity};
use serde_json::{Value as Json, json};
use tokio_tungstenite::tungstenite::Message;

use super::super::feed_gate::tests::{Fixture, GRANTED, WITHHELD, write};
use super::super::feed_gate::{DENIED, REVOKED};
use super::super::{Cursor, FeedFrame, Params, feed_hub::Hub};
use super::FluentFeed;
use crate::{SharedStore, StoreHandle};

#[path = "feed_auth_tests.rs"]
mod feed_auth_tests;

const ROOT: &str = quipu::schema::ROOT_GRAPH_IRI;
const COUNT: &str = "urn:fluent:count";

/// A store whose `urn:subject urn:count` slot is a declared `sum` fluent, with
/// the granted and withheld graphs registered.
fn shared() -> SharedStore {
    with_policy("sum")
}

fn with_policy(policy: &str) -> SharedStore {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes(
            "quipu-fluents-v1",
            include_str!("../../shapes/fluents-v1.ttl"),
            "2026-11-12T00:00:00Z",
        )
        .unwrap();
    store
        .load_shapes(
            "feed-binding",
            &format!(
                "<urn:count-shape> <http://www.w3.org/ns/shacl#path> <urn:count>; \
                 <http://www.w3.org/ns/shacl#targetNode> <urn:subject>; \
                 <{}currentValuePolicy> \"{policy}\" .",
                quipu::namespace::QUIPU_FLUENT
            ),
            "2026-11-12T00:00:00Z",
        )
        .unwrap();
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(store));
    write(&shared, GRANTED, "urn:granted:seed");
    write(&shared, WITHHELD, "urn:withheld:seed");
    shared
}

/// Append one `sum` increment to `fluent` in `graph`; its transaction.
fn add(shared: &SharedStore, graph: &str, fluent: &str, event: &str, value: i64) -> i64 {
    append(shared, graph, fluent, event, Scalar::Integer(value))
}

fn append(shared: &SharedStore, graph: &str, fluent: &str, event: &str, value: Scalar) -> i64 {
    let request = AppendRequest {
        graph: graph.into(),
        fluent: fluent.into(),
        event: format!("urn:event:{event}"),
        subject: "urn:subject".into(),
        predicate: "urn:count".into(),
        property_shape: "urn:count-shape".into(),
        as_of: "2026-11-12T01:00:00Z".into(),
        value,
    };
    let identity = Identity {
        principal: "urn:writer:feed-test".into(),
        credential_id: Some("feed-test".into()),
        auth_class: "named_bearer".into(),
        attestation: Default::default(),
    };
    with_identity(Some(identity), || {
        shared.lock().append_fluent_observation(&request).unwrap()
    })
}

fn cursor(store: &SharedStore, since: i64, graph: &str, fluent: &str) -> Cursor {
    let params: Params = serde_json::from_value(json!({"graph": graph})).unwrap();
    let mut cursor = Cursor::open(store.clone(), since, params, false, None);
    cursor.fluent = Some(FluentFeed::new(store, graph, fluent));
    cursor
}

async fn frame(cursor: &mut Cursor) -> FeedFrame {
    tokio::time::timeout(Duration::from_secs(5), cursor.next_frame())
        .await
        .expect("a frame within 5 s")
        .expect("an open subscription")
}

/// A `quipu.fluent` frame's `(tx, value)`, checking its exact shape.
fn change(frame: &FeedFrame, fluent: &str) -> (i64, Json) {
    assert_eq!(frame.event, "quipu.fluent", "{}", frame.data);
    let data: Json = serde_json::from_str(&frame.data).unwrap();
    let tx = data["tx"].as_i64().unwrap();
    assert_eq!(frame.id, Some(tx));
    assert_eq!(data["fluent"], fluent);
    assert_eq!(data.as_object().unwrap().len(), 3, "{data}");
    (tx, data["value"].clone())
}

fn sum(n: i64) -> Json {
    json!([{"Integer": n}])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_set_refuses_only_the_first_oversized_change_without_reading_ahead() {
    let store = with_policy("set");
    let prefix = Scalar::Term(format!(
        "\"{}\"",
        "x".repeat(quipu::feed_parts::MAX_FRAME_BYTES - 512)
    ));
    let start = append(&store, ROOT, COUNT, "prefix", prefix);
    let first = add(&store, ROOT, COUNT, "a", 1);
    let second = add(&store, ROOT, COUNT, "b", 2);
    let large = Scalar::Term(format!("\"{}\"", "y".repeat(512)));
    let refused = append(&store, ROOT, COUNT, "large", large);
    add(&store, ROOT, COUNT, "later", 3);

    let mut sub = cursor(&store, start, ROOT, COUNT);
    for tx in [first, second] {
        assert_eq!(frame(&mut sub).await.id, Some(tx));
        assert_eq!(sub.offset(), tx);
        assert_eq!(sub.fluent.as_ref().unwrap().scanned, tx);
        assert!(sub.pending.is_empty());
    }
    let mut resumed = cursor(&store, second, ROOT, COUNT);
    let error = frame(&mut resumed).await;
    assert_eq!(error.event, "quipu.error");
    assert!(error.data.contains("frame budget"), "{}", error.data);
    assert_eq!(error.id, None);
    assert_eq!(resumed.fluent.as_ref().unwrap().scanned, refused);
    assert!(resumed.pending.is_empty());
    assert_eq!(resumed.offset(), second);
    assert_eq!(resumed.delivered, second);
    assert_eq!(resumed.next_frame().await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sum_increments_send_values_and_an_unchanged_projection_sends_nothing() {
    let store = shared();
    let start = store.read().latest_tx_id().unwrap();
    let mut sub = cursor(&store, start, ROOT, COUNT);
    let three = add(&store, ROOT, COUNT, "a", 3);
    assert_eq!(change(&frame(&mut sub).await, COUNT), (three, sum(3)));
    // A zero increment is an observation, not a change of value.
    add(&store, ROOT, COUNT, "zero", 0);
    let five = add(&store, ROOT, COUNT, "b", 2);
    assert_eq!(change(&frame(&mut sub).await, COUNT), (five, sum(5)));
    assert_eq!(sub.offset(), five);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_subscription_neither_loses_nor_repeats_a_change() {
    let store = shared();
    let first = add(&store, ROOT, COUNT, "a", 1);
    add(&store, ROOT, COUNT, "zero", 0);
    let second = add(&store, ROOT, COUNT, "b", 1);
    // From the beginning, the history replays one frame per change.
    let mut sub = cursor(&store, 0, ROOT, COUNT);
    let (last, value) = change(&frame(&mut sub).await, COUNT);
    assert_eq!((last, value), (first, sum(1)));
    // The consumer resumes from the last id it applied.
    drop(sub);
    // More changes while disconnected.
    let third = add(&store, ROOT, COUNT, "c", 4);
    let fourth = add(&store, ROOT, COUNT, "d", -6);
    let mut resumed = cursor(&store, last, ROOT, COUNT);
    let mut got = Vec::new();
    while got.len() < 3 {
        got.push(change(&frame(&mut resumed).await, COUNT));
    }
    assert_eq!(
        got,
        vec![(second, sum(2)), (third, sum(6)), (fourth, sum(0))]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_sum_matches_uninterrupted_playback_across_interleaved_graphs() {
    let withheld = "urn:fluent:withheld";
    let store = shared();
    let start = store.read().latest_tx_id().unwrap();
    let mut control = cursor(&store, start, GRANTED, COUNT);
    let mut reader = cursor(&store, start, GRANTED, COUNT);

    add(&store, WITHHELD, withheld, "other-first", 100);
    let first = add(&store, GRANTED, COUNT, "first", 3);
    assert_eq!(change(&frame(&mut control).await, COUNT), (first, sum(3)));
    let (last, value) = change(&frame(&mut reader).await, COUNT);
    assert_eq!((last, value), (first, sum(3)));
    drop(reader);

    add(&store, WITHHELD, withheld, "other-second", 200);
    add(&store, GRANTED, COUNT, "zero", 0);
    let second = add(&store, GRANTED, COUNT, "second", 4);
    add(&store, WITHHELD, withheld, "other-third", 300);
    let third = add(&store, GRANTED, COUNT, "third", -2);
    let playback = [
        change(&frame(&mut control).await, COUNT),
        change(&frame(&mut control).await, COUNT),
    ];
    assert_eq!(playback, [(second, sum(7)), (third, sum(5))]);

    let mut resumed = cursor(&store, last, GRANTED, COUNT);
    for expected in playback {
        assert_eq!(change(&frame(&mut resumed).await, COUNT), expected);
    }

    add(&store, WITHHELD, withheld, "other-live", 400);
    let live = add(&store, GRANTED, COUNT, "live", 6);
    for sub in [&mut control, &mut resumed] {
        assert_eq!(change(&frame(sub).await, COUNT), (live, sum(11)));
    }
    // A distinct next frame exposes a repeated live update without a quiet timeout.
    let next = add(&store, GRANTED, COUNT, "next", 1);
    for sub in [&mut control, &mut resumed] {
        assert_eq!(change(&frame(sub).await, COUNT), (next, sum(12)));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scoped_caller_follows_only_its_granted_graph_until_revoked() {
    let mut fixture = Fixture::new();
    let store = shared();
    let granted = "urn:fluent:granted";
    let withheld = "urn:fluent:withheld";
    add(&store, WITHHELD, withheld, "w", 9);
    let mut denied = cursor(&store, 0, WITHHELD, withheld);
    assert_eq!(denied.authorize(&fixture.scope()).await, Err(DENIED));

    let start = store.read().latest_tx_id().unwrap();
    let mut sub = cursor(&store, start, GRANTED, granted);
    assert_eq!(sub.authorize(&fixture.scope()).await, Ok(()));
    let first = add(&store, GRANTED, granted, "g1", 2);
    assert_eq!(change(&frame(&mut sub).await, granted), (first, sum(2)));

    fixture.set_revoked(true);
    add(&store, GRANTED, granted, "g2", 3);
    assert_eq!(frame(&mut sub).await, FeedFrame::error(REVOKED));
    assert_eq!(
        sub.offset(),
        first,
        "the withheld change is not acknowledged"
    );
    assert_eq!(sub.next_frame().await, None, "the subscription has ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fluent_without_observations_waits_and_an_unknown_graph_ends() {
    let store = shared();
    let start = store.read().latest_tx_id().unwrap();
    // A fluent is declared by its first observation: until then it has no
    // value and sends nothing.
    let mut sub = cursor(&store, start, ROOT, COUNT);
    let pending = tokio::time::timeout(Duration::from_millis(300), sub.next_frame()).await;
    assert!(pending.is_err(), "no frame before the first value");
    let first = add(&store, ROOT, COUNT, "a", 4);
    assert_eq!(change(&frame(&mut sub).await, COUNT), (first, sum(4)));

    let mut unknown = cursor(&store, 0, "urn:graph:none", COUNT);
    let refused = frame(&mut unknown).await;
    assert_eq!(refused.event, "quipu.error");
    assert!(
        refused.data.starts_with("fluent read refused"),
        "{refused:?}"
    );
    assert_eq!(unknown.next_frame().await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warm_ring_at_head_does_not_hide_invalid_subscriptions() {
    let store = shared();
    let hub = Hub::of(&store);
    let head = store.read().latest_tx_id().unwrap();
    let mut watch = hub.watch();
    tokio::time::timeout(Duration::from_secs(5), watch.wait_for(|tx| *tx == head))
        .await
        .unwrap()
        .unwrap();
    for (graph, fluent) in [("urn:graph:none", COUNT), (ROOT, "bad iri")] {
        let label = if graph == ROOT { "ROOT" } else { graph };
        assert_eq!(hub.touches(label, head), Some((false, head)));
        let mut sub = cursor(&store, head, graph, fluent);
        let refused = frame(&mut sub).await;
        assert_eq!(refused.event, "quipu.error");
        assert!(refused.data.starts_with("fluent read refused"));
        assert_eq!(sub.next_frame().await, None);
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(shared: &SharedStore) -> Socket {
    let app = axum::Router::new()
        .route(
            "/feed/ws",
            axum::routing::get(super::super::feed_ws::feed_ws),
        )
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio_tungstenite::connect_async(format!("ws://{addr}/feed/ws"))
        .await
        .unwrap()
        .0
}

async fn send(socket: &mut Socket, message: Json) {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap();
}

/// The next non-heartbeat message, if one arrives within `within`.
async fn next(socket: &mut Socket, within: Duration) -> Option<Json> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let left = deadline.checked_duration_since(tokio::time::Instant::now())?;
        let message = tokio::time::timeout(left, socket.next())
            .await
            .ok()??
            .ok()?;
        if let Message::Text(text) = message {
            let json: Json = serde_json::from_str(text.as_str()).unwrap();
            if json["event"] != "quipu.heartbeat" {
                return Some(json);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_fluent_subscriptions_read_nothing_for_other_graphs() {
    let store = shared();
    let mut socket = serve(&store).await;
    let since = store.read().latest_tx_id().unwrap();
    for s in 0..20 {
        let subscribe = json!({"op": "subscribe", "sub": format!("f{s}"), "feed": "fluent",
            "fluent": COUNT, "graph": ROOT, "since": since});
        send(&mut socket, subscribe).await;
    }
    // The change feed beside them is unchanged.
    send(
        &mut socket,
        json!({"op": "subscribe", "sub": "board", "feed": "changes", "since": since,
            "graph": GRANTED}),
    )
    .await;
    // Each subscription's first read finds nothing and it waits on the hub.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let hub = Hub::of(&store);
    let reads = || hub.fluent_reads.load(Ordering::Relaxed);
    let before = reads();
    for i in 0..3 {
        let tx = write(&store, GRANTED, &format!("urn:granted:{i}"));
        let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
        assert_eq!(frame["sub"], "board");
        assert_eq!(frame["id"], tx.to_string());
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reads(), before, "a commit to another graph read a fluent");

    let tx = add(&store, ROOT, COUNT, "a", 7);
    let mut subs = std::collections::BTreeSet::new();
    for _ in 0..20 {
        let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
        assert_eq!(frame["event"], "quipu.fluent", "{frame}");
        assert_eq!(frame["id"], tx.to_string());
        let data: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
        assert_eq!(data, json!({"fluent": COUNT, "value": sum(7), "tx": tx}));
        subs.insert(frame["sub"].as_str().unwrap().to_string());
    }
    assert_eq!(subs.len(), 20);
    // One read per subscription per commit, and a late hint may add one.
    let spent = reads() - before;
    assert!((20..=40).contains(&spent), "fluent reads {spent}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_fluent_subscribe_is_refused_and_the_connection_stays() {
    let store = shared();
    let mut socket = serve(&store).await;
    for (sub, extra) in [
        ("no-graph", json!({"fluent": COUNT})),
        ("no-fluent", json!({"graph": ROOT})),
        (
            "filtered",
            json!({"fluent": COUNT, "graph": ROOT, "types": ["x"]}),
        ),
    ] {
        let mut subscribe = json!({"op": "subscribe", "sub": sub, "feed": "fluent"});
        for (key, value) in extra.as_object().unwrap() {
            subscribe[key] = value.clone();
        }
        send(&mut socket, subscribe).await;
        let refused = next(&mut socket, Duration::from_secs(5)).await.unwrap();
        assert_eq!(refused["sub"], sub);
        assert_eq!(refused["event"], "quipu.error", "{refused}");
    }
    let since = store.read().latest_tx_id().unwrap();
    send(
        &mut socket,
        json!({"op": "subscribe", "sub": "ok", "feed": "fluent", "fluent": COUNT,
            "graph": ROOT, "since": since}),
    )
    .await;
    let tx = add(&store, ROOT, COUNT, "a", 1);
    let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(frame["sub"], "ok");
    assert_eq!(frame["id"], tx.to_string());
}
