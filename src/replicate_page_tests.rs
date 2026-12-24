//! What a page costs the source, counted in `SQLite` VM steps: a new follower
//! of a small graph does not pay for the rest of the log, and a follower near
//! the head does not pay for the size of its graph.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::tests::{BOARD, identity, request};
use super::*;
use crate::store::Datum;
use crate::types::{Op, Value};

const T: &str = "2026-10-24T00:00:00Z";
const OTHER: &str = "urn:graph:other";

/// One transaction asserting `rows` facts in `graph`.
fn fill(store: &mut Store, graph: &str, tag: &str, rows: usize) {
    let g = store.graph_create(graph).unwrap();
    let datums: Vec<Datum> = (0..rows)
        .map(|i| Datum {
            entity: store.intern(&format!("urn:{tag}:{i}")).unwrap(),
            attribute: store.intern("urn:p:title").unwrap(),
            value: Value::Str(format!("{tag} {i}")),
            valid_from: T.into(),
            valid_to: None,
            op: Op::Assert,
        })
        .collect();
    store.transact_to_graph(&datums, T, None, None, g).unwrap();
}

/// VM steps, in units of 64, that a session's first page after `since` takes.
/// Also checks that the page carries `expected` transactions.
fn first_page_steps(store: &Store, since: i64, expected: usize) -> u64 {
    let (mut session, _) =
        Session::open(store, &request(store, since), "s".into(), identity()).unwrap();
    let steps = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&steps);
    store
        .conn
        .progress_handler(
            64,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let result = session.poll(store, 64, None);
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    let (frames, _) = result.unwrap();
    let txs = frames.iter().filter(|f| f.event == event::TX).count();
    assert_eq!(txs, expected, "{frames:?}");
    steps.load(Ordering::Relaxed)
}

/// Many facts in another graph, then a small board at the end of the log.
fn small_board_after(others: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    fill(&mut store, OTHER, "other", others);
    for i in 0..3 {
        fill(&mut store, BOARD, &format!("item{i}"), 2);
    }
    store
}

#[test]
fn a_first_page_of_a_small_graph_does_not_visit_the_other_rows() {
    let few = first_page_steps(&small_board_after(200), 0, 3);
    let many = first_page_steps(&small_board_after(5_000), 0, 3);
    assert!(
        many <= few + 10,
        "the first page grew with the other graph: {few} -> {many}"
    );
}

#[test]
fn a_page_near_the_head_does_not_visit_the_rest_of_its_graph() {
    let steps = |rows| {
        let mut store = Store::open_in_memory().unwrap();
        fill(&mut store, BOARD, "old", rows);
        let since = store.latest_tx_id().unwrap();
        fill(&mut store, BOARD, "new", 2);
        first_page_steps(&store, since, 1)
    };
    let (small, large) = (steps(200), steps(5_000));
    assert!(
        large <= small + 10,
        "a page near the head grew with its graph: {small} -> {large}"
    );
}
