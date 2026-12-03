//! The same typed boundary across pull, stream catch-up and hub replay.
use super::*;
use quipu::{
    Store,
    store::Datum,
    types::{Op, Value as FactValue},
};

const GRAPH: &str = "urn:test:migrating";
const OTHER: &str = "urn:test:unrelated";
const AT: &str = "2026-01-01T00:00:00Z";

fn write(store: &mut Store, graph: i64, name: &str) -> quipu::Result<i64> {
    let datum = Datum {
        entity: store.intern(name)?,
        attribute: store.intern("urn:test:p")?,
        value: FactValue::Int(1),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    store.transact_to_graph(&[datum], AT, None, None, graph)
}

fn fixture() -> (SharedStore, i64) {
    let mut store = Store::open_in_memory().unwrap();
    let graph = store.graph_create(GRAPH).unwrap();
    store.graph_create(OTHER).unwrap();
    let old = write(&mut store, graph, "urn:before").unwrap();
    (
        Arc::new(super::super::handle::StoreHandle::writer_only(store)),
        old,
    )
}

fn migrate(shared: &SharedStore) -> quipu::store::member_boundary::MemberMigrationBoundary {
    let mut store = shared.lock();
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let (_, boundary) = store
        .with_member_migration(GRAPH, 2, "cutover", AT, |s| write(s, graph, "urn:crossing"))
        .unwrap();
    boundary
}

#[tokio::test]
async fn pull_and_sse_resume_preserve_the_same_typed_refusal() {
    use futures::StreamExt;
    let (shared, old) = fixture();
    let boundary = migrate(&shared);
    let params = serde_json::from_value(json!({"since":old, "graph":GRAPH})).unwrap();
    let response =
        match feed::changes_get(State(shared.clone()), HeaderMap::new(), Query(params)).await {
            Ok(_) => panic!("pre-boundary pull succeeded"),
            Err(error) => error.into_response(),
        };
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let pull: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(pull, boundary.refusal(false));

    // A membership catch-up can already have scanned beyond the boundary.
    // Its delivered cursor must still refuse, in the same read snapshot.
    let params =
        serde_json::from_value(json!({"since":boundary.restart_tx, "graph":GRAPH})).unwrap();
    match feed::changes_get_with_cursor(
        State(shared.clone()),
        HeaderMap::new(),
        Query(params),
        Some(old),
    )
    .await
    {
        Ok(_) => panic!("scan hint bypassed the delivered cursor boundary"),
        Err(error) => assert_eq!(error.member_boundary_refusal().unwrap(), pull),
    }

    let mut headers = HeaderMap::new();
    headers.insert("last-event-id", old.to_string().parse().unwrap());
    let response = changes_stream(
        State(shared.clone()),
        headers,
        Query(serde_json::from_value(json!({"graph":GRAPH})).unwrap()),
    )
    .await;
    let mut body = response.into_body().into_data_stream();
    let frame = tokio::time::timeout(Duration::from_secs(2), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let frame = std::str::from_utf8(&frame).unwrap();
    assert!(frame.contains("event: quipu.error"), "{frame}");
    let data = frame
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(data).unwrap(), pull);
    assert!(!frame.contains("id:"));
    assert!(body.next().await.is_none());

    // WebSockets and SSE both call Cursor::next_frame. Resume at the returned
    // coordinate and deliver the first later transaction, without an epoch reset.
    let next = {
        let mut store = shared.lock();
        let g = store.lookup(GRAPH).unwrap().unwrap();
        write(&mut store, g, "urn:after").unwrap()
    };
    let mut cursor = Cursor::open(
        shared,
        boundary.restart_tx,
        serde_json::from_value(json!({"graph":GRAPH})).unwrap(),
        true,
        None,
    );
    assert_eq!(cursor.next_frame().await.unwrap().id, Some(next));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ring_replay_checks_original_cursor_even_after_scanning_other_graphs() {
    let (shared, old) = fixture();
    let hub = feed_hub::Hub::of(&shared);
    let mut head = hub.watch();
    let boundary = migrate(&shared);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if *head.borrow_and_update() >= boundary.restart_tx {
                break;
            }
            head.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let mut scanned = boundary.restart_tx;
    let served = hub.serve_filtered(
        old,
        &feed_hub::RecordFilter {
            graph: Some(GRAPH),
            ..Default::default()
        },
        &mut scanned,
    );
    let feed_hub::Serve::Refused(body) = served else {
        panic!("ring bypassed boundary")
    };
    assert_eq!(body, boundary.refusal(false));
    // An all-graphs replay makes its wider scope explicit.
    let served = hub.serve_filtered(old, &Default::default(), &mut scanned);
    let feed_hub::Serve::Refused(body) = served else {
        panic!("all-graph ring bypassed boundary")
    };
    assert_eq!(body["all_graphs"], true);
    assert!(matches!(
        hub.serve_filtered(
            old,
            &feed_hub::RecordFilter {
                graph: Some(OTHER),
                ..Default::default()
            },
            &mut scanned
        ),
        feed_hub::Serve::Wait
    ));
    // The transport receives the exact same ring error without advancing ACKs.
    let mut cursor = Cursor::open(
        shared,
        old,
        serde_json::from_value(json!({"graph":GRAPH})).unwrap(),
        true,
        None,
    );
    cursor.scanned = boundary.restart_tx;
    cursor.hub = Some((hub.clone(), hub.watch()));
    let frame = cursor.next_frame().await.unwrap();
    assert_eq!(frame.event, "quipu.error");
    assert_eq!(
        serde_json::from_str::<Value>(&frame.data).unwrap(),
        boundary.refusal(false)
    );
    assert_eq!(cursor.offset(), old);
    assert!(cursor.next_frame().await.is_none());
}
