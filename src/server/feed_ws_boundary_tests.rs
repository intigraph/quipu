//! A graph migration refusal carried by the WebSocket envelope: the same typed
//! body a pull returns, nothing acknowledged or leaked from other graphs, and a
//! restart coordinate that works exactly as the client reads it off the wire.
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;

use super::{BOARD, Duration, Json, OTHER, T, connect, json, next, send, serve, subscribe, write};

const WAIT: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_subscription_gets_the_pull_refusal_and_restarts_from_its_coordinate() {
    let (shared, url) = serve().await;
    let old = shared.read().latest_tx_id().unwrap();
    // Unrelated commits on both sides of a crossing that itself writes facts.
    write(&shared, OTHER, "urn:unrelated:before");
    let boundary = {
        let mut store = shared.lock();
        let graph = store.registered_graph_id(BOARD).unwrap().unwrap();
        let datum = quipu::store::Datum {
            entity: store.intern("urn:crossing").unwrap(),
            attribute: store.intern("urn:p:title").unwrap(),
            value: quipu::types::Value::Str("crossing".into()),
            valid_from: T.into(),
            valid_to: None,
            op: quipu::types::Op::Assert,
        };
        store
            .with_member_migration(BOARD, 2, "cutover", T, |s| {
                s.transact_to_graph(&[datum], T, None, None, graph)
            })
            .unwrap()
            .1
    };
    assert!(old < boundary.boundary_tx && boundary.boundary_tx < boundary.restart_tx);
    write(&shared, OTHER, "urn:unrelated:after");

    let params = serde_json::from_value(json!({"since": old, "graph": BOARD})).unwrap();
    let pull = crate::feed::changes_get(State(shared.clone()), HeaderMap::new(), Query(params))
        .await
        .err()
        .expect("a pull across the boundary is refused")
        .into_response();
    assert_eq!(pull.status(), StatusCode::CONFLICT);
    let pull = axum::body::to_bytes(pull.into_body(), 4096).await.unwrap();
    let pull: Json = serde_json::from_slice(&pull).unwrap();
    assert_eq!(pull["code"], "member_migration_boundary");

    let mut socket = connect(&url).await;
    send(&mut socket, subscribe("stale", old, BOARD)).await;
    let refused = next(&mut socket, WAIT).await.expect("a refusal");
    // The whole envelope: the body is a JSON string, no `id` acknowledges
    // anything, and `last` is still the cursor the client sent.
    let data = refused["data"].as_str().expect("data is a string");
    assert_eq!(
        refused,
        json!({"sub": "stale", "event": "quipu.error", "data": data, "last": old})
    );
    assert_eq!(serde_json::from_str::<Json>(data).unwrap(), pull);
    for hidden in [OTHER, "urn:unrelated", "urn:crossing"] {
        assert!(!data.contains(hidden), "{hidden} leaked: {data}");
    }

    // Restart only from what the wire supplied.
    let restart = serde_json::from_str::<Json>(data).unwrap()["restart"].take();
    let since = restart["since"].as_i64().unwrap();
    let graph = restart["graph"].as_str().unwrap();
    send(&mut socket, subscribe("fresh", since, graph)).await;
    write(&shared, OTHER, "urn:unrelated:live");
    let first = write(&shared, BOARD, "urn:after:1");
    // The second commit is a sentinel: a repeat of the first, a crossing
    // record, or a frame for the refused subscription would arrive before it.
    let second = write(&shared, BOARD, "urn:after:2");
    for (tx, entity) in [(first, "urn:after:1"), (second, "urn:after:2")] {
        let frame = next(&mut socket, WAIT).await.expect("a change frame");
        assert_eq!(frame["event"], "quipu.changes", "{frame}");
        assert_eq!(frame["sub"], "fresh");
        assert_eq!(frame["id"], tx.to_string());
        let page: Json = serde_json::from_str(frame["data"].as_str().unwrap()).unwrap();
        let records = page["records"].as_array().unwrap();
        assert_eq!(records.len(), 1, "{page}");
        assert_eq!(records[0]["tx"], tx);
        assert_eq!(records[0]["graph"], BOARD);
        assert_eq!(records[0]["entity"], entity);
    }
    assert_eq!(next(&mut socket, Duration::from_millis(250)).await, None);
}
