//! Controls for [`QueryCountSnapshot`]: graph counts are shared within one
//! query snapshot, per store and per graph, never across a nesting boundary,
//! and the budget is recomputed at every check.
//!
//! Each test changes the true count while a snapshot is installed, so the
//! answer shows whether the cached count or a fresh one decided it. Asserting
//! the answer on an unchanged graph would pass either way.

use super::*;
use crate::schema::ROOT_GRAPH;
use crate::store::Datum;
use crate::types::{Op, Value};

fn datum(store: &Store, s: &str, op: Op) -> Datum {
    Datum {
        entity: store.intern(s).unwrap(),
        attribute: store.intern("urn:p").unwrap(),
        value: Value::Ref(store.intern("urn:o").unwrap()),
        valid_from: "2026-01-01T00:00:00Z".to_string(),
        valid_to: None,
        op,
    }
}

/// A store with `n` current facts in ROOT and a budget of `budget`.
fn store_with(n: usize, budget: usize) -> Store {
    let mut s = Store::open_in_memory().unwrap();
    let facts: Vec<Datum> = (0..n)
        .map(|i| datum(&s, &format!("urn:s{i}"), Op::Assert))
        .collect();
    s.transact(&facts, "2026-01-01T00:00:00Z", Some("test"), None)
        .unwrap();
    s.set_read_model_max_triples(budget);
    s
}

/// Grow ROOT by `n` facts behind the snapshot's back. A query cannot do this
/// to its own snapshot; the test does it to tell a cached count from a fresh
/// one.
fn grow(s: &mut Store, from: usize, n: usize) {
    let facts: Vec<Datum> = (from..from + n)
        .map(|i| datum(s, &format!("urn:s{i}"), Op::Assert))
        .collect();
    s.transact(&facts, "2026-01-01T00:00:01Z", Some("test"), None)
        .unwrap();
}

fn cached(s: &Store, g: i64) -> Option<usize> {
    s.query_fact_counts
        .borrow()
        .as_ref()
        .and_then(|counts| counts.get(&g).copied())
}

#[test]
fn a_fitting_count_is_shared_within_one_snapshot() {
    let mut s = store_with(1, 2);
    let snapshot = QueryCountSnapshot::install(&s);
    assert!(s.read_model_affordable(ROOT_GRAPH), "1 fact fits 2");
    assert_eq!(cached(&s, ROOT_GRAPH), Some(1));
    drop(snapshot);
    assert!(
        s.query_fact_counts.borrow().is_none(),
        "the snapshot ends with its guard"
    );

    // Control: without a snapshot a fit is never reused (unchanged rule).
    grow(&mut s, 1, 3);
    assert!(!s.read_model_affordable(ROOT_GRAPH), "4 facts do not fit 2");
}

#[test]
fn the_snapshot_answers_without_recounting() {
    let mut s = store_with(1, 2);
    // The guard borrows the store immutably and `grow` needs it mutably, so
    // this sets the snapshot state the guard would install directly.
    let outer = s.query_fact_counts.replace(Some(Default::default()));
    assert!(outer.is_none());
    assert!(s.read_model_affordable(ROOT_GRAPH));
    grow(&mut s, 1, 3);
    assert_eq!(s.current_fact_count(ROOT_GRAPH).unwrap(), 4, "control");
    assert!(
        s.read_model_affordable(ROOT_GRAPH),
        "within one snapshot the first count decides; no second COUNT ran"
    );
    *s.query_fact_counts.borrow_mut() = None;
    assert!(
        !s.read_model_affordable(ROOT_GRAPH),
        "a new snapshot (here: none) counts afresh"
    );
}

#[test]
fn counts_are_kept_per_graph() {
    let mut s = store_with(1, 10);
    let other = s.graph_create("urn:graph:other").unwrap();
    let data = vec![datum(&s, "urn:x", Op::Assert)];
    s.transact_graph_batches(&[(other, data)], "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    let _snapshot = QueryCountSnapshot::install(&s);
    assert!(s.read_model_affordable(ROOT_GRAPH));
    assert_eq!(cached(&s, other), None, "ROOT's count is not other's");
    assert!(s.read_model_affordable(other));
    assert_eq!(cached(&s, ROOT_GRAPH), Some(1));
    assert_eq!(cached(&s, other), Some(1));
}

#[test]
fn counts_are_kept_per_store() {
    let a = store_with(1, 10);
    let b = store_with(3, 10);
    let _snapshot = QueryCountSnapshot::install(&a);
    assert!(a.read_model_affordable(ROOT_GRAPH));
    assert!(b.read_model_affordable(ROOT_GRAPH));
    assert_eq!(cached(&a, ROOT_GRAPH), Some(1));
    assert!(
        b.query_fact_counts.borrow().is_none(),
        "a snapshot on one store records nothing on another"
    );
}

#[test]
fn a_nested_snapshot_neither_sees_nor_leaks_counts() {
    let s = store_with(1, 10);
    let outer = QueryCountSnapshot::install(&s);
    assert!(s.read_model_affordable(ROOT_GRAPH));
    assert_eq!(cached(&s, ROOT_GRAPH), Some(1));
    {
        let _inner = QueryCountSnapshot::install(&s);
        assert_eq!(cached(&s, ROOT_GRAPH), None, "inner starts empty");
        s.query_fact_counts
            .borrow_mut()
            .as_mut()
            .unwrap()
            .insert(ROOT_GRAPH, 99);
    }
    assert_eq!(
        cached(&s, ROOT_GRAPH),
        Some(1),
        "the outer snapshot is restored, without the inner's count"
    );
    drop(outer);
    assert!(s.query_fact_counts.borrow().is_none());
}

#[test]
fn the_budget_is_recomputed_at_every_check() {
    let s = store_with(3, 10);
    let _snapshot = QueryCountSnapshot::install(&s);
    assert!(s.read_model_affordable(ROOT_GRAPH), "3 fits 10");
    s.set_read_model_max_triples(2);
    assert!(
        !s.read_model_affordable(ROOT_GRAPH),
        "the cached count is judged against the CURRENT budget"
    );
    s.set_read_model_max_triples(10);
    assert!(s.read_model_affordable(ROOT_GRAPH));
}

#[test]
fn the_budget_accounts_for_models_built_mid_snapshot() {
    let mut s = store_with(3, 5);
    let other = s.graph_create("urn:graph:other").unwrap();
    let data: Vec<Datum> = (0..3)
        .map(|i| datum(&s, &format!("urn:x{i}"), Op::Assert))
        .collect();
    s.transact_graph_batches(&[(other, data)], "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    let _snapshot = QueryCountSnapshot::install(&s);
    assert!(s.read_model_affordable(ROOT_GRAPH), "3 fits 5 alone");
    drop(s.read_model_for(other).unwrap());
    assert!(
        !s.read_model_affordable(ROOT_GRAPH),
        "3 more beside a resident 3 exceeds 5, from the cached count"
    );
}
