//! `GET /feed/ws` end to end over a real loopback server: many filters share
//! a few connections, N change subscriptions cost one hub read per commit,
//! frames are the SSE frames byte for byte, resume loses nothing, and a refused
//! message leaves the connection open.
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};
use serde_json::{Value as Json, json};
use tokio_tungstenite::tungstenite::Message;

use super::super::feed_hub::Hub;
use crate::{SharedStore, StoreHandle};

const T: &str = "2026-10-25T00:00:00Z";
const BOARD: &str = "urn:graph:board";
const OTHER: &str = "urn:graph:other";

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_boundary_ws_refusal_has_restart_and_leaves_other_scopes_live() {
    let (shared, url) = serve().await;
    let old = shared.read().latest_tx_id().unwrap();
    let boundary = shared
        .lock()
        .with_member_migration(BOARD, 1, "cutover", T, |_| Ok(()))
        .unwrap()
        .1;
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("member", old, BOARD)).await;
    let frame = next(&mut socket, Duration::from_secs(3)).await.unwrap();
    assert_eq!(frame["event"], "quipu.error");
    assert_eq!(frame["last"], old);
    assert!(frame.get("id").is_none());
    let data: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
    assert_eq!(data, boundary.refusal(false));

    send(&mut socket, subscribe("other", old, OTHER)).await;
    let other = write(&shared, OTHER, "urn:unaffected");
    let frame = next(&mut socket, Duration::from_secs(3)).await.unwrap();
    assert_eq!(frame["event"], "quipu.changes");
    assert_eq!(frame["sub"], "other");
    assert_eq!(frame["id"], other.to_string());

    send(
        &mut socket,
        subscribe("restarted", boundary.restart_tx, BOARD),
    )
    .await;
    let after = write(&shared, BOARD, "urn:restarted");
    let frame = next(&mut socket, Duration::from_secs(3)).await.unwrap();
    assert_eq!(frame["sub"], "restarted");
    assert_eq!(frame["id"], after.to_string());
}

fn write(shared: &SharedStore, graph: &str, entity: &str) -> i64 {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(format!("title of {entity}")),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let g = match store.registered_graph_id(graph).unwrap() {
        Some(g) => g,
        None => store.graph_create(graph).unwrap(),
    };
    store.transact_to_graph(&[datum], T, None, None, g).unwrap()
}

/// A store with both graphs registered, served on a loopback port.
async fn serve() -> (SharedStore, String) {
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap()));
    write(&shared, BOARD, "urn:seed");
    write(&shared, OTHER, "urn:x:seed");
    let app = axum::Router::new()
        .route("/feed/ws", axum::routing::get(super::feed_ws))
        .route(
            "/changes/stream",
            axum::routing::get(super::super::changes_stream),
        )
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (shared, format!("ws://{addr}/feed/ws"))
}

async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn send(socket: &mut Socket, message: Json) {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap();
}

/// The next non-heartbeat message, within `within`.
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

fn subscribe(sub: &str, since: i64, graph: &str) -> Json {
    json!({"op": "subscribe", "sub": sub, "feed": "changes", "since": since, "graph": graph})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ninety_filters_share_three_connections() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut sockets = Vec::new();
    for c in 0..3 {
        let mut socket = connect(&url).await;
        for s in 0..30 {
            send(&mut socket, subscribe(&format!("c{c}s{s}"), since, BOARD)).await;
        }
        sockets.push(socket);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let tx = write(&shared, BOARD, "urn:item:1");
    for socket in &mut sockets {
        let mut seen = std::collections::BTreeSet::new();
        while seen.len() < 30 {
            let frame = next(socket, Duration::from_secs(5)).await.expect("a frame");
            assert_eq!(frame["event"], "quipu.changes", "{frame}");
            assert_eq!(frame["id"], tx.to_string());
            seen.insert(frame["sub"].as_str().unwrap().to_string());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_change_subscriptions_cost_one_hub_read_per_commit() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    for s in 0..20 {
        send(&mut socket, subscribe(&format!("s{s}"), since, BOARD)).await;
    }
    // Every subscription attaches to the hub after its first store page.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let hub = Hub::of(&shared);
    let reads = || hub.reads.load(std::sync::atomic::Ordering::Relaxed);
    let catchup = || hub.catchup_reads.load(std::sync::atomic::Ordering::Relaxed);
    let (before, before_catchup) = (reads(), catchup());
    for i in 0..3 {
        write(&shared, BOARD, &format!("urn:item:{i}"));
        for _ in 0..20 {
            next(&mut socket, Duration::from_secs(5))
                .await
                .expect("a frame");
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A write commits once; a late hint may wake one empty read per commit.
    let hub_reads = reads() - before;
    assert!((3..=6).contains(&hub_reads), "hub reads {hub_reads}");
    assert_eq!(
        catchup(),
        before_catchup,
        "a subscriber read the store itself"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frame_is_the_sse_frame_byte_for_byte() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let tx = write(&shared, BOARD, "urn:item:1");
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("board", since, BOARD)).await;
    let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(frame["id"], tx.to_string());

    // The same cursor over SSE, from the store.
    let page = crate::feed::changes_get(
        axum::extract::State(shared.clone()),
        axum::http::HeaderMap::new(),
        axum::extract::Query(
            serde_json::from_value(json!({"since": since, "limit": 1,
                "capture": "old_and_new_values", "graph": BOARD}))
            .unwrap(),
        ),
    )
    .await
    .unwrap()
    .0;
    let stable = |page: &Json| {
        json!({"records": page["records"], "since": page["since"], "next_tx": page["next_tx"],
               "capture": page["capture"], "source": page["source"]})
    };
    let sent: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
    assert_eq!(stable(&sent), stable(&page));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resuming_from_the_last_cursor_loses_nothing() {
    let (shared, url) = serve().await;
    let start = shared.read().latest_tx_id().unwrap();
    let mut txs = Vec::new();
    for i in 0..3 {
        txs.push(write(&shared, BOARD, &format!("urn:item:{i}")));
    }
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("board", start, BOARD)).await;
    let first = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    let last: i64 = first["id"].as_str().unwrap().parse().unwrap();
    drop(socket);
    // More commits while disconnected.
    for i in 3..5 {
        txs.push(write(&shared, BOARD, &format!("urn:item:{i}")));
    }
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("board", last, BOARD)).await;
    let mut got = vec![last];
    while got.len() < txs.len() {
        let frame = next(&mut socket, Duration::from_secs(5))
            .await
            .expect("a frame");
        got.push(frame["id"].as_str().unwrap().parse().unwrap());
    }
    assert_eq!(got, txs);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filtered_subscriptions_resume_independently_on_one_socket() {
    const ITEM: &str = "urn:item:a";
    const STATUS: &str = "urn:p:status";
    const TITLE: &str = "urn:p:title";

    let (shared, url) = serve().await;
    let commit = |graph: &str, rows: &[(&str, &str, &str)]| {
        let mut store = shared.lock();
        let graph = store.registered_graph_id(graph).unwrap().unwrap();
        let data: Vec<_> = rows
            .iter()
            .map(|&(entity, attribute, value)| Datum {
                entity: store.intern(entity).unwrap(),
                attribute: store.intern(attribute).unwrap(),
                value: Value::Str(value.into()),
                valid_from: T.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect();
        store
            .transact_to_graph(&data, T, None, None, graph)
            .unwrap()
    };
    let filtered = |field: &str, iri: &str, since| {
        let mut request = subscribe(field, since, BOARD);
        request[field] = json!([iri]);
        request
    };

    async fn delta(socket: &mut Socket) -> (String, i64, Json) {
        let frame = next(socket, Duration::from_secs(5))
            .await
            .expect("missing delta");
        assert_eq!(frame["event"], "quipu.changes", "{frame}");
        let tx: i64 = frame["id"].as_str().unwrap().parse().unwrap();
        let page: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
        assert_eq!(page["next_tx"], tx);
        let records = page["records"].as_array().unwrap();
        assert_eq!(records.len(), 1, "{frame}");
        let r = &records[0];
        assert_eq!(r["tx"], tx);
        assert_eq!(r["graph"], BOARD);
        assert_eq!(r["op"], "assert");
        (
            frame["sub"].as_str().unwrap().to_owned(),
            tx,
            json!([r["entity"], r["attribute"], r["value"]]),
        )
    }

    let start = shared.read().latest_tx_id().unwrap();
    let first = commit(BOARD, &[(ITEM, TITLE, "first")]);
    let both = commit(BOARD, &[(ITEM, STATUS, "open")]);
    let mut socket = connect(&url).await;
    // Apply the shared transaction only on the predicate subscription.
    // Resuming both at the higher cursor would silently skip it on subject.
    send(&mut socket, filtered("predicate", STATUS, start)).await;
    let (sub, predicate, row) = delta(&mut socket).await;
    assert_eq!(
        (sub.as_str(), predicate, row),
        ("predicate", both, json!([ITEM, STATUS, "open"]))
    );
    send(&mut socket, filtered("subject", ITEM, start)).await;
    let (sub, subject, row) = delta(&mut socket).await;
    assert_eq!(
        (sub.as_str(), subject, row),
        ("subject", first, json!([ITEM, TITLE, "first"]))
    );
    assert!(subject < predicate);
    drop(socket);

    let title = commit(BOARD, &[(ITEM, TITLE, "second")]);
    commit(OTHER, &[(ITEM, STATUS, "wrong graph")]);
    let status = commit(BOARD, &[("urn:item:b", STATUS, "pending")]);
    commit(BOARD, &[("urn:item:c", TITLE, "irrelevant")]);
    let mut socket = connect(&url).await;
    send(&mut socket, filtered("subject", ITEM, subject)).await;
    send(&mut socket, filtered("predicate", STATUS, predicate)).await;

    // Preserve order within each subscription, allowing any interleaving.
    let mut subjects = Vec::new();
    let mut predicates = Vec::new();
    for _ in 0..3 {
        let (sub, tx, row) = delta(&mut socket).await;
        match sub.as_str() {
            "subject" => subjects.push((tx, row)),
            "predicate" => predicates.push((tx, row)),
            _ => panic!("unexpected subscription {sub}"),
        }
    }
    assert_eq!(
        subjects,
        [
            (both, json!([ITEM, STATUS, "open"])),
            (title, json!([ITEM, TITLE, "second"]))
        ]
    );
    assert_eq!(
        predicates,
        [(status, json!(["urn:item:b", STATUS, "pending"]))]
    );

    // Both subscriptions have replayed. Each sees a different slice of one live commit.
    let live = commit(
        BOARD,
        &[(ITEM, TITLE, "third"), ("urn:item:b", STATUS, "closed")],
    );
    let mut frames = [delta(&mut socket).await, delta(&mut socket).await];
    frames.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        frames,
        [
            (
                "predicate".into(),
                live,
                json!(["urn:item:b", STATUS, "closed"])
            ),
            ("subject".into(), live, json!([ITEM, TITLE, "third"])),
        ]
    );
    assert_eq!(next(&mut socket, Duration::from_millis(250)).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_message_leaves_the_connection_open() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    for (message, why) in [
        (json!({"op": "dance"}), "unknown op"),
        (
            json!({"op": "subscribe", "sub": "x", "feed": "bogus"}),
            "feed",
        ),
        (
            json!({"op": "subscribe", "sub": "x", "feed": "changes", "types": ["t"]}),
            "scope",
        ),
        (json!({"op": "unsubscribe", "sub": "never"}), "no such"),
    ] {
        send(&mut socket, message).await;
        let reply = next(&mut socket, Duration::from_secs(5)).await.unwrap();
        assert_eq!(reply["event"], "quipu.error", "{why}: {reply}");
    }
    send(&mut socket, subscribe("board", since, BOARD)).await;
    send(&mut socket, subscribe("board", since, BOARD)).await;
    let duplicate = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(duplicate["event"], "quipu.error");
    assert_eq!(duplicate["sub"], "board");
    // The connection still serves the open subscription.
    let tx = write(&shared, BOARD, "urn:item:1");
    let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(frame["id"], tx.to_string());
}

/// A subscription that is already delivering outlives refusals of other
/// messages on its connection: same name, next matching commit, nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_subscription_survives_refused_sibling_messages() {
    async fn expect_board(socket: &mut Socket, tx: i64, entity: &str) {
        let frame = next(socket, Duration::from_secs(5)).await.expect("a delta");
        assert_eq!(frame["event"], "quipu.changes", "{frame}");
        assert_eq!(frame["sub"], "board", "{frame}");
        assert_eq!(frame["id"], tx.to_string(), "{frame}");
        let page: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
        assert_eq!(page["next_tx"], tx);
        let records = page["records"].as_array().unwrap();
        assert_eq!(records.len(), 1, "{frame}");
        assert_eq!(records[0]["tx"], tx);
        assert_eq!(records[0]["graph"], BOARD);
        assert_eq!(records[0]["entity"], entity);
    }

    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("board", since, BOARD)).await;
    let first = write(&shared, BOARD, "urn:item:1");
    expect_board(&mut socket, first, "urn:item:1").await;

    // The sibling names the control graph, so accepting it by mistake would
    // deliver the control commit below.
    let mut malformed = subscribe("sibling", first, OTHER);
    malformed["since"] = json!("not a cursor");
    for (message, sub, why) in [
        (malformed, "sibling", "since must be an integer cursor"),
        (
            json!({"op": "unsubscribe", "sub": "never"}),
            "never",
            "no such subscription",
        ),
    ] {
        send(&mut socket, message).await;
        let reply = next(&mut socket, Duration::from_secs(5))
            .await
            .expect("a refusal");
        assert_eq!(
            reply,
            json!({"event": "quipu.error", "sub": sub, "data": why})
        );
    }

    let control = write(&shared, OTHER, "urn:x:1");
    let second = write(&shared, BOARD, "urn:item:2");
    assert!(first < control && control < second);
    expect_board(&mut socket, second, "urn:item:2").await;
    assert_eq!(next(&mut socket, Duration::from_millis(250)).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_holds_at_most_thirty_two_subscriptions() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    for s in 0..32 {
        send(&mut socket, subscribe(&format!("s{s}"), since, BOARD)).await;
    }
    send(&mut socket, subscribe("one-too-many", since, BOARD)).await;
    let refused = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(refused["event"], "quipu.error");
    assert_eq!(refused["sub"], "one-too-many");
    // Unsubscribing frees a place.
    send(&mut socket, json!({"op": "unsubscribe", "sub": "s0"})).await;
    send(&mut socket, subscribe("now-fits", since, OTHER)).await;
    let tx = write(&shared, OTHER, "urn:x:1");
    let frame = next(&mut socket, Duration::from_secs(5)).await.unwrap();
    assert_eq!(frame["sub"], "now-fits");
    assert_eq!(frame["id"], tx.to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_subscriptions_cost_no_reads() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    for s in 0..10 {
        send(&mut socket, subscribe(&format!("s{s}"), since, BOARD)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let hub = Hub::of(&shared);
    let reads = || hub.reads.load(std::sync::atomic::Ordering::Relaxed);
    let catchup = || hub.catchup_reads.load(std::sync::atomic::Ordering::Relaxed);
    let (before, before_catchup) = (reads(), catchup());
    // No commits: nothing is read, whatever the number of subscribers.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(reads(), before, "an idle hub read the store");
    assert_eq!(
        catchup(),
        before_catchup,
        "an idle subscriber read the store"
    );
    assert!(
        next(&mut socket, Duration::from_millis(200))
            .await
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transaction_over_the_frame_budget_crosses_whole_and_byte_exact() {
    use sha2::{Digest, Sha256};
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("board", since, BOARD)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // ~1.5 MB in one transaction: over the 1 MiB frame budget.
    let tx = {
        let mut store = shared.lock();
        let g = store.registered_graph_id(BOARD).unwrap().unwrap();
        let datums: Vec<Datum> = (0..30)
            .map(|i| Datum {
                entity: store.intern(&format!("urn:big:{i}")).unwrap(),
                attribute: store.intern("urn:p:body").unwrap(),
                value: Value::Str("x".repeat(50_000)),
                valid_from: T.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect();
        store.transact_to_graph(&datums, T, None, None, g).unwrap()
    };
    let begin = next(&mut socket, Duration::from_secs(10)).await.unwrap();
    assert_eq!(begin["event"], "quipu.changes.begin", "{begin}");
    assert!(begin.get("id").is_none(), "only the barrier carries an id");
    let mut hasher = Sha256::new();
    let mut parts = 0;
    let commit = loop {
        let frame = next(&mut socket, Duration::from_secs(10)).await.unwrap();
        match frame["event"].as_str().unwrap() {
            "quipu.changes.part" => {
                assert!(frame.get("id").is_none());
                hasher.update(frame["data"].as_str().unwrap().as_bytes());
                parts += 1;
            }
            "quipu.changes.commit" => break frame,
            other => panic!("unexpected {other}"),
        }
    };
    assert!(parts >= 2, "{parts} parts");
    assert_eq!(commit["id"], tx.to_string());
    let summary: Json = serde_json::from_str(commit["data"].as_str().unwrap()).unwrap();
    assert_eq!(summary["parts"], parts);
    assert_eq!(summary["digest"], hex::encode(hasher.finalize()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_connection_never_delays_another() {
    let (shared, url) = serve().await;
    let since = shared.read().latest_tx_id().unwrap();
    let mut stalled = connect(&url).await;
    let mut live = connect(&url).await;
    send(&mut stalled, subscribe("slow", since, BOARD)).await;
    send(&mut live, subscribe("fast", since, BOARD)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // ~6 MB while `stalled` reads nothing, enough to fill its socket buffers.
    let mut txs = Vec::new();
    let started = std::time::Instant::now();
    for i in 0..60 {
        let tx = {
            let mut store = shared.lock();
            let g = store.registered_graph_id(BOARD).unwrap().unwrap();
            let datum = Datum {
                entity: store.intern(&format!("urn:bulk:{i}")).unwrap(),
                attribute: store.intern("urn:p:body").unwrap(),
                value: Value::Str("y".repeat(100_000)),
                valid_from: T.into(),
                valid_to: None,
                op: Op::Assert,
            };
            store.transact_to_graph(&[datum], T, None, None, g).unwrap()
        };
        txs.push(tx);
        let frame = next(&mut live, Duration::from_secs(5))
            .await
            .expect("the live connection fell behind the stalled one");
        assert_eq!(frame["id"], tx.to_string());
    }
    assert!(started.elapsed() < Duration::from_secs(30));
    // The stalled connection converges once it reads again: nothing lost.
    let mut got = Vec::new();
    while got.len() < txs.len() {
        let frame = next(&mut stalled, Duration::from_secs(10))
            .await
            .expect("a frame");
        got.push(frame["id"].as_str().unwrap().parse::<i64>().unwrap());
    }
    assert_eq!(got, txs);
}

/// The live facts of a graph, by meaning (term ids differ per store).
fn facts(store: &Store, graph: &str) -> std::collections::BTreeSet<String> {
    let Some(g) = store.registered_graph_id(graph).unwrap() else {
        return std::collections::BTreeSet::new();
    };
    let page = store
        .changes_after(
            0,
            10_000,
            quipu::store::changes::Capture::NewValues,
            Some(g),
        )
        .unwrap();
    page.records
        .iter()
        .map(|r| {
            format!(
                "{} {} {} {}",
                r["op"], r["entity"], r["attribute"], r["value"]
            )
        })
        .collect()
}

/// Read up to `limit` frames into `applier`; `true` once it reaches `head`.
async fn follow(
    socket: &mut Socket,
    store: &mut Store,
    applier: &mut quipu::applier::Applier,
    head: i64,
    limit: usize,
) -> bool {
    for _ in 0..limit {
        if applier.progress().is_some_and(|p| p.source_tx >= head) {
            return true;
        }
        let Some(frame) = next(socket, Duration::from_secs(10)).await else {
            return false;
        };
        let event = frame["event"].as_str().unwrap();
        let data = frame["data"].as_str().unwrap();
        applier.apply_frame(store, event, data, 0).unwrap();
    }
    applier.progress().is_some_and(|p| p.source_tx >= head)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drop_at_every_frame_boundary_still_converges() {
    let (shared, url) = serve().await;
    // A fresh replica's cursor is 0: the applier refuses a page that does not
    // continue from it, so every consumer here starts from the beginning.
    let since = 0;
    // Small transactions around one that crosses as begin, parts and commit.
    write(&shared, BOARD, "urn:item:a");
    {
        let mut store = shared.lock();
        let g = store.registered_graph_id(BOARD).unwrap().unwrap();
        let datums: Vec<Datum> = (0..25)
            .map(|i| Datum {
                entity: store.intern(&format!("urn:big:{i}")).unwrap(),
                attribute: store.intern("urn:p:body").unwrap(),
                value: Value::Str("z".repeat(50_000)),
                valid_from: T.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect();
        store.transact_to_graph(&datums, T, None, None, g).unwrap();
    }
    write(&shared, BOARD, "urn:item:b");
    write(&shared, BOARD, "urn:item:c");
    let head = shared.read().latest_tx_id().unwrap();
    let want = facts(&shared.read(), BOARD);

    // Count the frames of one uninterrupted pass.
    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("all", since, BOARD)).await;
    let mut total = 0;
    loop {
        let frame = next(&mut socket, Duration::from_secs(10)).await.unwrap();
        total += 1;
        if frame["id"].as_str() == Some(head.to_string().as_str()) {
            break;
        }
    }
    drop(socket);
    assert!(total >= 6, "{total} frames; the fixture must chunk");

    for cut in 1..total {
        let mut store = Store::open_in_memory().unwrap();
        let mut applier = quipu::applier::Applier::open(&store).unwrap();
        let mut socket = connect(&url).await;
        send(&mut socket, subscribe("all", since, BOARD)).await;
        follow(&mut socket, &mut store, &mut applier, head, cut).await;
        drop(socket);
        // A restart: reopen from the persisted cursor; a half chunk is gone.
        let mut applier = quipu::applier::Applier::open(&store).unwrap();
        let resume = applier.progress().map_or(since, |p| p.source_tx);
        let mut socket = connect(&url).await;
        send(&mut socket, subscribe("all", resume, BOARD)).await;
        assert!(
            follow(&mut socket, &mut store, &mut applier, head, 1_000).await,
            "cut {cut}: never reached the head"
        );
        assert_eq!(facts(&store, BOARD), want, "cut {cut}: diverged");
    }
}

/// A subscription that ends on its own (here: an unregistered graph, one
/// error, then the task finishes) frees its process-wide place at once,
/// without the connection sending anything else. The live subscription beside
/// it keeps its place, so the count cannot pass by never counting at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_subscription_frees_its_place_without_another_message() {
    static QUOTA: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let count = || QUOTA.load(std::sync::atomic::Ordering::Acquire);
    let (store, _url) = serve().await;
    let (outbox, mut frames) = tokio::sync::mpsc::channel(64);
    let mut subs = std::collections::HashMap::new();
    let live =
        json!({"op": "subscribe", "sub": "live", "feed": "changes", "since": 0, "graph": BOARD});
    assert!(
        super::handle(
            &store,
            &super::Scope::current(),
            &live.to_string(),
            &mut subs,
            &outbox,
            &QUOTA
        )
        .is_none()
    );
    let gone = json!({"op": "subscribe", "sub": "gone", "feed": "changes", "since": 0,
                      "graph": "urn:not-registered"});
    assert!(
        super::handle(
            &store,
            &super::Scope::current(),
            &gone.to_string(),
            &mut subs,
            &outbox,
            &QUOTA
        )
        .is_none()
    );
    assert_eq!(count(), 2);
    let error = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame: Json = serde_json::from_str(&frames.recv().await.unwrap()).unwrap();
            if frame["sub"] == "gone" && frame["event"] == "quipu.error" {
                return frame;
            }
        }
    })
    .await
    .expect("the unregistered graph is refused on the subscription");
    assert_eq!(error["sub"], "gone");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !subs["gone"].task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        count(),
        1,
        "the finished subscription still holds its place"
    );
    assert!(!subs["live"].task.is_finished());
    for (_, sub) in subs.drain() {
        sub.task.abort();
        let _ = sub.task.await;
    }
    assert_eq!(count(), 0, "an aborted subscription releases its place");
}

#[path = "feed_ws_sub_name_tests.rs"]
mod sub_name;

#[path = "feed_ws_boundary_tests.rs"]
mod boundary;
