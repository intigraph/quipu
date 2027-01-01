//! The change feed's shared reader: one store read per committed transaction
//! whatever the number of subscribers, pages identical to a filtered store
//! read, catch-up behind the ring, and filtered delivery across a log epoch change.
use std::sync::Arc;
use std::time::Duration;

use quipu::store::changes::Capture;
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};
use serde_json::Value as Json;

use super::{Hub, Serve};
use crate::{SharedStore, StoreHandle};

pub(super) const T: &str = "2026-10-24T00:00:00Z";
pub(super) const BOARD: &str = "urn:graph:board";
pub(super) const OTHER: &str = "urn:graph:other";

pub(super) fn write(shared: &SharedStore, graph: &str, entity: &str) {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(format!("title of {entity}")),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    // Reuse a registered graph: graph_create commits (and hints) on its own,
    // which would make one write two commits.
    let g = match store.registered_graph_id(graph).unwrap() {
        Some(g) => g,
        None => store.graph_create(graph).unwrap(),
    };
    store.transact_to_graph(&[datum], T, None, None, g).unwrap();
}

pub(super) fn shared() -> SharedStore {
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap()));
    write(&shared, BOARD, "urn:seed");
    write(&shared, OTHER, "urn:x:seed");
    shared
}

/// Wait until the hub's ring head reaches the store's latest transaction.
pub(crate) async fn settled(shared: &SharedStore, hub: &Hub) {
    let latest = shared.read().latest_tx_id().unwrap();
    let mut head = hub.watch();
    for _ in 0..200 {
        if *head.borrow_and_update() >= latest {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_millis(50), head.changed()).await;
    }
    panic!("hub head never reached {latest}");
}

/// Wait until the hub's reader has gone quiet: no read for 100 ms. A write can
/// commit more than one transaction, and a late hint wakes one more (empty)
/// read; measuring before it ends would charge it to the wrong step.
pub(super) async fn quiet(hub: &Hub) {
    let reads = || hub.reads.load(std::sync::atomic::Ordering::Relaxed);
    let mut last = reads();
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let now = reads();
        if now == last {
            return;
        }
        last = now;
    }
}

/// The page fields that do not depend on when the page was read.
pub(super) fn stable(page: &Json) -> Json {
    serde_json::json!({
        "records": page["records"], "since": page["since"], "next_tx": page["next_tx"],
        "capture": page["capture"], "source": page["source"],
    })
}

fn store_page(shared: &SharedStore, cursor: i64, graph: Option<&str>) -> Json {
    let store = shared.read();
    let g = graph.map(|iri| store.lookup(iri).unwrap().unwrap());
    store
        .changes_after(cursor, 1, Capture::OldAndNewValues, g)
        .unwrap()
        .to_json()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_subscribers_cost_one_store_read_per_commit() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    quiet(&hub).await;
    let mut cursors = [shared.read().latest_tx_id().unwrap(); 10];
    let mut scanned = [0; 10];
    let reads = || hub.reads.load(std::sync::atomic::Ordering::Relaxed);
    for i in 0..5 {
        let before = reads();
        write(&shared, BOARD, &format!("urn:item:{i}"));
        settled(&shared, &hub).await;
        quiet(&hub).await;
        assert_eq!(
            reads() - before,
            1,
            "commit {i}: one store read, whatever the number of subscribers"
        );
        // Serving all ten subscribers reads nothing.
        for (cursor, scanned) in cursors.iter_mut().zip(scanned.iter_mut()) {
            let Serve::Page(page) = hub.serve(*cursor, Some(BOARD), scanned) else {
                panic!("subscriber not served from the ring");
            };
            *cursor = page["next_tx"].as_i64().unwrap();
        }
        assert_eq!(reads() - before, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ring_page_equals_the_filtered_store_page() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let start = shared.read().latest_tx_id().unwrap();
    write(&shared, OTHER, "urn:x:1");
    write(&shared, BOARD, "urn:item:1");
    write(&shared, OTHER, "urn:x:2");
    settled(&shared, &hub).await;
    for graph in [Some(BOARD), Some(OTHER), None] {
        let mut cursor = start;
        let mut scanned = 0;
        loop {
            let served = hub.serve(cursor, graph, &mut scanned);
            let want = store_page(&shared, cursor, graph);
            match served {
                Serve::Page(page) => {
                    assert_eq!(stable(&page), stable(&want), "graph {graph:?} at {cursor}");
                    cursor = page["next_tx"].as_i64().unwrap();
                }
                Serve::Wait => {
                    assert!(want["records"].as_array().unwrap().is_empty());
                    break;
                }
                Serve::CatchUp => panic!("a cursor inside the ring must not catch up"),
                Serve::Refused(body) => panic!("unexpected boundary: {body}"),
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cursor_behind_the_ring_catches_up_from_the_store() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let mut scanned = 0;
    // The seed transaction predates the hub: the ring starts after it.
    assert!(matches!(
        hub.serve(0, Some(BOARD), &mut scanned),
        Serve::CatchUp
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_graphs_never_push_a_subscriber_into_catch_up() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let cursor = shared.read().latest_tx_id().unwrap();
    let mut scanned = 0;
    for i in 0..3 {
        write(&shared, OTHER, &format!("urn:x:{i}"));
        settled(&shared, &hub).await;
        assert!(matches!(
            hub.serve(cursor, Some(BOARD), &mut scanned),
            Serve::Wait
        ));
    }
    assert_eq!(scanned, shared.read().latest_tx_id().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_log_epoch_empties_the_ring() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let cursor = shared.read().latest_tx_id().unwrap();
    write(&shared, BOARD, "urn:item:1");
    write(&shared, OTHER, "urn:x:old");
    settled(&shared, &hub).await;
    let mut scanned = 0;
    assert!(matches!(
        hub.serve(cursor, Some(BOARD), &mut scanned),
        Serve::Page(_)
    ));
    shared
        .lock()
        .mint_log_epoch("test: history removed")
        .unwrap();
    write(&shared, BOARD, "urn:item:2");
    settled(&shared, &hub).await;
    let mut scanned = 0;
    assert!(
        matches!(hub.serve(cursor, Some(BOARD), &mut scanned), Serve::CatchUp),
        "a page of the old epoch was served from memory"
    );

    // The reset starts the ring at the observed head. Resume there in the new epoch.
    let start = shared.read().latest_tx_id().unwrap();
    let board = ["urn:item:3", "urn:item:4"];
    let other = ["urn:x:1", "urn:x:2"];
    for (item, x) in board.into_iter().zip(other) {
        write(&shared, BOARD, item);
        write(&shared, OTHER, x);
    }
    settled(&shared, &hub).await;

    for (graph, expected) in [(BOARD, board), (OTHER, other)] {
        let mut cursor = start;
        let mut scanned = 0;
        for entity in expected {
            let Serve::Page(page) = hub.serve(cursor, Some(graph), &mut scanned) else {
                panic!("expected {entity} from the ring after {cursor}");
            };
            let want = store_page(&shared, cursor, Some(graph));
            assert_eq!(stable(&page), stable(&want), "{graph} at {cursor}");
            let records = page["records"].as_array().unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0]["entity"], entity);
            cursor = page["next_tx"].as_i64().unwrap();
        }
        assert!(matches!(
            hub.serve(cursor, Some(graph), &mut scanned),
            Serve::Wait
        ));
    }
}

/// A real `/changes/stream` subscriber; its frames, as `(event, id)`.
fn subscribe(
    shared: &SharedStore,
    since: i64,
    graph: &str,
) -> tokio::sync::mpsc::Receiver<(String, String)> {
    use futures::StreamExt;
    let params =
        serde_json::from_value(serde_json::json!({"since": since, "graph": graph})).unwrap();
    let (frames, received) = tokio::sync::mpsc::channel(64);
    let shared = shared.clone();
    tokio::spawn(async move {
        let response = super::super::changes_stream(
            axum::extract::State(shared),
            axum::http::HeaderMap::new(),
            axum::extract::Query(params),
        )
        .await;
        let mut body = response.into_body().into_data_stream();
        let mut buffer = String::new();
        while let Some(Ok(chunk)) = body.next().await {
            buffer.push_str(std::str::from_utf8(&chunk).unwrap());
            while let Some(end) = buffer.find("\n\n") {
                let block: String = buffer.drain(..end + 2).collect();
                let field = |name: &str| {
                    block
                        .lines()
                        .find_map(|l| l.strip_prefix(name))
                        .unwrap_or_default()
                        .to_string()
                };
                let event = field("event: ");
                if !event.is_empty() && frames.send((event, field("id: "))).await.is_err() {
                    return;
                }
            }
        }
    });
    received
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_graph_behind_the_ring_floor_stops_reading_the_store() {
    // BOARD's last transaction predates the hub; OTHER moves the store past
    // it, so the ring's floor is above the subscriber's cursor.
    let shared = shared();
    let board_last = shared.read().latest_tx_id().unwrap() - 1;
    write(&shared, OTHER, "urn:x:before");
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let mut frames = subscribe(&shared, board_last, BOARD);
    quiet(&hub).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let catchup = || hub.catchup_reads.load(std::sync::atomic::Ordering::Relaxed);
    let before = catchup();

    // Commits in other graphs only: served from the ring, no store read.
    for i in 0..3 {
        write(&shared, OTHER, &format!("urn:x:{i}"));
        settled(&shared, &hub).await;
    }
    quiet(&hub).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        catchup(),
        before,
        "unrelated commits sent the subscriber to the store"
    );

    // And nothing in scope is lost: the next BOARD commit arrives.
    write(&shared, BOARD, "urn:item:after");
    let board_tx = shared.read().latest_tx_id().unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(5), frames.recv())
        .await
        .expect("the BOARD commit never arrived")
        .unwrap();
    assert_eq!(frame, ("quipu.changes".to_string(), board_tx.to_string()));
}

/// One transaction with a title AND a status record for `entity`, so a
/// predicate or subject filter has records to keep and to drop.
fn write_two(shared: &SharedStore, graph: &str, entity: &str, status: &str) {
    let mut store = shared.lock();
    let e = store.intern(entity).unwrap();
    let datum = |store: &mut Store, attribute: &str, value: String| Datum {
        entity: e,
        attribute: store.intern(attribute).unwrap(),
        value: Value::Str(value),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let data = [
        datum(&mut store, "urn:p:title", format!("title of {entity}")),
        datum(&mut store, "urn:p:status", status.to_string()),
    ];
    let g = match store.registered_graph_id(graph).unwrap() {
        Some(g) => g,
        None => store.graph_create(graph).unwrap(),
    };
    store.transact_to_graph(&data, T, None, None, g).unwrap();
}

/// aegis-n0wc.3: predicate and subject filters give the same page from the
/// ring as from the store, for every combination, including an IRI the store
/// has never seen (matches nothing on both paths).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ring_page_equals_the_store_page_for_predicate_and_subject_filters() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let start = shared.read().latest_tx_id().unwrap();
    write_two(&shared, BOARD, "urn:item:1", "open");
    write_two(&shared, OTHER, "urn:item:2", "open");
    write(&shared, BOARD, "urn:item:3");
    write_two(&shared, BOARD, "urn:item:2", "closed");
    settled(&shared, &hub).await;
    type Case = (
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
    );
    let cases: [Case; 6] = [
        (None, Some("urn:p:status"), None),
        (None, None, Some("urn:item:2")),
        (Some(BOARD), Some("urn:p:status"), None),
        (None, Some("urn:p:status"), Some("urn:item:1,urn:item:3")),
        (None, Some("urn:p:never-written"), None),
        (
            Some(BOARD),
            Some("urn:p:title,urn:p:status"),
            Some("urn:item:3"),
        ),
    ];
    for (graph, predicate, subject) in cases {
        let filter = super::RecordFilter {
            graph,
            predicates: predicate.map(|p| p.split(',').collect()),
            subjects: subject.map(|s| s.split(',').collect()),
            member: None,
        };
        let mut cursor = start;
        let mut scanned = 0;
        let mut pages = 0;
        loop {
            let served = hub.serve_filtered(cursor, &filter, &mut scanned);
            let store = shared.read();
            let ids = |list: Option<&str>| {
                list.map(|l| {
                    l.split(',')
                        .filter_map(|iri| store.lookup(iri).unwrap())
                        .collect::<Vec<_>>()
                })
            };
            let scope = quipu::store::changes::TermScope {
                attributes: ids(predicate),
                entities: ids(subject),
            };
            let g = graph.map(|iri| store.lookup(iri).unwrap().unwrap());
            let want = store
                .changes_after_scoped(cursor, 1, Capture::OldAndNewValues, g, &scope)
                .unwrap()
                .to_json();
            let case = format!("{graph:?} {predicate:?} {subject:?} at {cursor}");
            match served {
                Serve::Page(page) => {
                    assert_eq!(stable(&page), stable(&want), "{case}");
                    cursor = page["next_tx"].as_i64().unwrap();
                    pages += 1;
                }
                Serve::Wait => {
                    assert!(want["records"].as_array().unwrap().is_empty(), "{case}");
                    break;
                }
                Serve::CatchUp => panic!("a cursor inside the ring must not catch up"),
                Serve::Refused(body) => panic!("unexpected boundary: {body}"),
            }
        }
        let expected_pages = match (graph, predicate, subject) {
            (None, Some("urn:p:status"), None) => 3,
            (None, None, Some("urn:item:2")) => 2,
            (Some(BOARD), Some("urn:p:status"), None) => 2,
            (None, Some("urn:p:status"), Some(_)) => 1,
            (None, Some("urn:p:never-written"), None) => 0,
            _ => 1,
        };
        assert_eq!(pages, expected_pages, "{graph:?} {predicate:?} {subject:?}");
    }
}

/// aegis-n0wc.3 controls: a status filter keeps only status records, and a
/// subject filter never carries another subject's records.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_predicate_filter_keeps_only_its_records_and_a_subject_filter_only_its_subject() {
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let start = shared.read().latest_tx_id().unwrap();
    write_two(&shared, BOARD, "urn:item:a", "open");
    write_two(&shared, BOARD, "urn:item:b", "open");
    settled(&shared, &hub).await;
    let status = super::RecordFilter {
        predicates: Some(["urn:p:status"].into()),
        subjects: Some(["urn:item:a"].into()),
        ..super::RecordFilter::default()
    };
    let mut scanned = 0;
    let Serve::Page(page) = hub.serve_filtered(start, &status, &mut scanned) else {
        panic!("the item:a status change must be served");
    };
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 1, "only the status record: {records:?}");
    assert_eq!(records[0]["attribute"], "urn:p:status");
    assert_eq!(records[0]["entity"], "urn:item:a");
    assert_eq!(records[0]["sequence"], 0, "renumbered from 0");
    let after = page["next_tx"].as_i64().unwrap();
    // Negative control: item:b's transaction is skipped, not served.
    assert!(matches!(
        hub.serve_filtered(after, &status, &mut scanned),
        Serve::Wait
    ));
}

/// End the title [`write`] gave `entity`, in its own transaction.
fn retract_title(shared: &SharedStore, graph: &str, entity: &str) -> i64 {
    let mut store = shared.lock();
    let datum = Datum {
        entity: store.lookup(entity).unwrap().unwrap(),
        attribute: store.lookup("urn:p:title").unwrap().unwrap(),
        value: Value::Str(format!("title of {entity}")),
        valid_from: T.into(),
        valid_to: None,
        op: Op::Retract,
    };
    let g = store.registered_graph_id(graph).unwrap().unwrap();
    store.transact_to_graph(&[datum], T, None, None, g).unwrap()
}

/// Every title change of `subject` a new subscriber at `cursor` is served from
/// the ring, as `(next_tx, op, graph)`. Each page, and the empty one that ends
/// the walk, must equal the committed store's page at the same cursor.
fn title_changes(
    shared: &SharedStore,
    hub: &Hub,
    graph: Option<&str>,
    subject: &str,
    mut cursor: i64,
) -> Vec<(i64, String, String)> {
    let filter = super::RecordFilter {
        graph,
        predicates: Some(["urn:p:title"].into()),
        subjects: Some([subject].into()),
        member: None,
    };
    let store = shared.read();
    let id = |iri: &str| store.lookup(iri).unwrap().unwrap();
    let scope = quipu::store::changes::TermScope {
        attributes: Some(vec![id("urn:p:title")]),
        entities: Some(vec![id(subject)]),
    };
    let mut scanned = 0;
    let mut changes = Vec::new();
    loop {
        let want = store
            .changes_after_scoped(cursor, 1, Capture::OldAndNewValues, graph.map(id), &scope)
            .unwrap()
            .to_json();
        match hub.serve_filtered(cursor, &filter, &mut scanned) {
            Serve::Page(page) => {
                assert_eq!(stable(&page), stable(&want), "{graph:?} at {cursor}");
                cursor = page["next_tx"].as_i64().unwrap();
                for record in page["records"].as_array().unwrap() {
                    let field = |key: &str| record[key].as_str().unwrap().to_string();
                    changes.push((cursor, field("op"), field("graph")));
                }
            }
            Serve::Wait => {
                assert_eq!(want["records"], serde_json::json!([]), "{graph:?}");
                assert_eq!(want["next_tx"], cursor, "{graph:?}");
                return changes;
            }
            Serve::CatchUp => panic!("a cursor inside the ring must not catch up"),
            Serve::Refused(body) => panic!("unexpected boundary: {body}"),
        }
    }
}

/// A fact asserted, retracted and asserted again keeps all three changes in
/// the ring, each in its own graph, and a subscriber resuming past the retract
/// sees neither the ended assert again nor the new one twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filtered_ring_pages_match_the_store_across_a_retract_and_reassert() {
    const ITEM: &str = "urn:item:cycle";
    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let latest = || shared.read().latest_tx_id().unwrap();
    let changes = |graph, cursor| title_changes(&shared, &hub, graph, ITEM, cursor);
    let change = |tx: i64, op: &str, graph: &str| (tx, op.to_string(), graph.to_string());
    let start = latest();

    write(&shared, BOARD, ITEM);
    let asserted = latest();
    // The same fact in a second graph outlives BOARD's retract.
    write(&shared, OTHER, ITEM);
    let other_asserted = latest();
    let retracted = retract_title(&shared, BOARD, ITEM);
    // Another subject's title moves the head past the retract.
    write(&shared, BOARD, "urn:item:bystander");
    settled(&shared, &hub).await;
    assert!(latest() > retracted);
    for graph in [Some(BOARD), Some(OTHER), None] {
        assert_eq!(changes(graph, retracted), [], "{graph:?}: resurrected");
    }

    // The reassert shares its transaction with a status the filter drops.
    write_two(&shared, BOARD, ITEM, "open");
    let reasserted = latest();
    let other_retracted = retract_title(&shared, OTHER, ITEM);
    settled(&shared, &hub).await;

    let board = [
        change(asserted, "assert", BOARD),
        change(retracted, "retract", BOARD),
        change(reasserted, "assert", BOARD),
    ];
    let other = [
        change(other_asserted, "assert", OTHER),
        change(other_retracted, "retract", OTHER),
    ];
    let mut both = [&board[..], &other[..]].concat();
    both.sort();
    for (graph, all) in [
        (Some(BOARD), &board[..]),
        (Some(OTHER), &other[..]),
        (None, &both[..]),
    ] {
        // Resuming at any commit serves exactly the later changes, once.
        for cursor in start..=other_retracted {
            let later: Vec<_> = all.iter().filter(|c| c.0 > cursor).cloned().collect();
            assert_eq!(changes(graph, cursor), later, "{graph:?} from {cursor}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_subscribers_cost_one_store_read_per_commit() {
    use super::RecordFilter;

    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    quiet(&hub).await;
    let start = shared.read().latest_tx_id().unwrap();
    let subject = RecordFilter {
        subjects: Some(["urn:item:b"].into()),
        ..Default::default()
    };
    let predicate = RecordFilter {
        predicates: Some(["urn:p:status"].into()),
        ..Default::default()
    };
    let other = RecordFilter {
        graph: Some(OTHER),
        ..Default::default()
    };
    let filters = [RecordFilter::default(), subject, predicate, other];
    let mut positions = [(start, 0); 4];
    let reads = || hub.reads.load(std::sync::atomic::Ordering::Relaxed);
    let both = &["urn:p:status", "urn:p:title"][..];
    let title = &["urn:p:title"][..];
    let status = &["urn:p:status"][..];
    // Expected attributes for all records, subject b, status and OTHER.
    for (graph, entity, state, expected) in [
        (BOARD, "urn:item:a", Some("open"), [both, &[], status, &[]]),
        (BOARD, "urn:item:b", None, [title, title, &[], &[]]),
        (OTHER, "urn:item:c", Some("open"), [both, &[], status, both]),
    ] {
        let before = reads();
        match state {
            Some(value) => write_two(&shared, graph, entity, value),
            None => write(&shared, graph, entity),
        }
        settled(&shared, &hub).await;
        quiet(&hub).await;
        let tx = shared.read().latest_tx_id().unwrap();
        assert_eq!(reads() - before, 1, "commit {tx}");
        for ((filter, (cursor, scanned)), want) in filters.iter().zip(&mut positions).zip(expected)
        {
            if !want.is_empty() {
                let Serve::Page(page) = hub.serve_filtered(*cursor, filter, scanned) else {
                    panic!("missing page for {filter:?} at {tx}");
                };
                assert_eq!(page["since"], *cursor);
                assert_eq!(page["next_tx"], tx);
                let mut attributes = Vec::new();
                for record in page["records"].as_array().unwrap() {
                    assert_eq!(record["entity"], entity);
                    assert_eq!(record["graph"], graph);
                    attributes.push(record["attribute"].as_str().unwrap());
                }
                attributes.sort_unstable();
                assert_eq!(attributes, want, "{filter:?} at {tx}");
                *cursor = tx;
            }
            for _ in 0..2 {
                assert!(matches!(
                    hub.serve_filtered(*cursor, filter, scanned),
                    Serve::Wait
                ));
                assert_eq!(*scanned, tx);
                assert_eq!(reads() - before, 1, "{filter:?} at {tx}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lagging_filtered_cursor_catches_up_without_replaying_its_live_peer() {
    use super::super::Cursor;
    use futures::FutureExt;
    use std::sync::atomic::Ordering;

    async fn next(cursor: &mut Cursor) -> i64 {
        let frame = cursor.next_frame().await.unwrap();
        assert_eq!(frame.event, "quipu.changes", "{}", frame.data);
        frame.id.unwrap()
    }

    let shared = shared();
    let hub = Hub::of(&shared);
    settled(&shared, &hub).await;
    let start = shared.read().latest_tx_id().unwrap();
    let open = || {
        let params = serde_json::from_value(serde_json::json!({
            "since": start, "graph": BOARD
        }))
        .unwrap();
        Cursor::open(shared.clone(), start, params, true, None)
    };
    let committed = || {
        let store = shared.read();
        let graph = store.lookup(BOARD).unwrap().unwrap();
        store
            .changes_after(start, 10, Capture::OldAndNewValues, Some(graph))
            .unwrap()
            .records
            .iter()
            .map(|record| record["tx"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let catchups = || hub.catchup_reads.load(Ordering::Relaxed);
    let (mut live, mut slow) = (open(), open());

    // The first store page attaches each cursor to the shared reader.
    write(&shared, BOARD, "urn:item:first");
    settled(&shared, &hub).await;
    let mut live_ids = vec![next(&mut live).await];
    let mut slow_ids = vec![next(&mut slow).await];
    let before = catchups();
    for (graph, entity) in [
        (BOARD, "urn:item:evicted"),
        (OTHER, "urn:x:skip"),
        (BOARD, "urn:item:retained"),
    ] {
        write(&shared, graph, entity);
        settled(&shared, &hub).await;
        if graph == BOARD {
            live_ids.push(next(&mut live).await);
        }
        assert!(live.next_frame().now_or_never().is_none());
    }

    // Evict through the missed match without filling the entire byte budget.
    {
        let mut ring = hub.ring.lock().unwrap();
        while ring.floor < live_ids[1] {
            let old = ring.entries.pop_front().unwrap();
            ring.bytes -= old.bytes;
            ring.floor = old.tx;
        }
        assert!(slow.offset() < ring.floor && ring.floor < live.offset());
    }
    assert_eq!(catchups(), before);
    slow_ids.push(next(&mut slow).await);
    assert_eq!(catchups(), before + 1);
    slow_ids.push(next(&mut slow).await);

    for count in [3, 4] {
        if count == 4 {
            write(&shared, BOARD, "urn:item:after");
            settled(&shared, &hub).await;
            live_ids.push(next(&mut live).await);
            slow_ids.push(next(&mut slow).await);
        }
        let expected = committed();
        assert_eq!(expected.len(), count);
        assert_eq!(live_ids, expected);
        assert_eq!(slow_ids, expected);
        assert!(live.next_frame().now_or_never().is_none());
        assert!(slow.next_frame().now_or_never().is_none());
        assert_eq!(catchups(), before + 1);
    }
}
