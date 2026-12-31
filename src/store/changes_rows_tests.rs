//! The log read and the graph read of a graph-set page return the same page,
//! and each is chosen where it is the cheaper one.
use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use super::*;
use crate::store::Datum;
use crate::store::changes::Capture;
use crate::types::{Op, Value};

const T: &str = "2026-10-24T00:00:00Z";

fn datum(store: &Store, entity: usize, value: usize, op: Op) -> Datum {
    Datum {
        entity: store.intern(&format!("urn:e:{entity}")).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(format!("v{value}")),
        valid_from: T.into(),
        valid_to: None,
        op,
    }
}

/// One transaction asserting `rows` facts in `graph`, about new entities.
fn fill(store: &mut Store, graph: i64, first: usize, rows: usize) -> i64 {
    let datums: Vec<Datum> = (first..first + rows)
        .map(|e| datum(store, e, 0, Op::Assert))
        .collect();
    store
        .transact_to_graph(&datums, T, None, None, graph)
        .unwrap()
}

fn plan(store: &Store, sql: &str) -> String {
    let mut stmt = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let args = vec![0_i64; stmt.parameter_count()];
    let steps: Vec<String> = stmt
        .query_map(rusqlite::params_from_iter(args), |r| r.get(3))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    steps.join(" | ")
}

#[test]
fn each_read_seeks_its_own_index() {
    let store = Store::open_in_memory().unwrap();
    let served = store.served_rows().unwrap();
    assert!(!served.is_empty());
    for graphs in [&[1_i64][..], &[1, 2][..]] {
        for sql in [
            PageRead::Log.txs_sql(graphs, served),
            PageRead::Log.counts_sql(graphs, served),
        ] {
            let plan = plan(&store, &sql);
            assert!(plan.contains("idx_tx (tx>?"), "{plan}");
            assert!(!plan.contains("idx_geav"), "{plan}");
            // No sort: the walk stops when the page is full.
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
        for sql in [
            PageRead::Graph.txs_sql(graphs, served),
            PageRead::Graph.counts_sql(graphs, served),
        ] {
            let plan = plan(&store, &sql);
            assert!(plan.contains("idx_geav (g=?)"), "{plan}");
            assert!(!plan.contains("idx_tx"), "{plan}");
        }
    }
}

#[test]
fn a_small_graph_late_in_the_log_is_read_through_the_graph_index() {
    let mut store = Store::open_in_memory().unwrap();
    let other = store.graph_create("urn:graph:other").unwrap();
    let small = store.graph_create("urn:graph:small").unwrap();
    fill(&mut store, other, 0, 400);
    let before = store.latest_tx_id().unwrap();
    fill(&mut store, small, 1_000, 4);
    assert_eq!(store.page_read(0, &[small]).unwrap(), PageRead::Graph);
    // Past the other rows, the log is as short as the graph.
    assert_eq!(store.page_read(before, &[small]).unwrap(), PageRead::Log);
    // The set is sized as a whole: one large graph in it decides.
    assert_eq!(store.page_read(0, &[small, other]).unwrap(), PageRead::Log);
}

#[test]
fn a_large_graph_near_the_head_is_read_through_the_transaction_index() {
    let mut store = Store::open_in_memory().unwrap();
    let large = store.graph_create("urn:graph:large").unwrap();
    let other = store.graph_create("urn:graph:other").unwrap();
    fill(&mut store, large, 0, 400);
    let near = store.latest_tx_id().unwrap();
    fill(&mut store, large, 1_000, 2);
    fill(&mut store, other, 2_000, 100);
    let head = store.latest_tx_id().unwrap();
    for since in [0, near, head] {
        assert_eq!(store.page_read(since, &[large]).unwrap(), PageRead::Log);
    }
}

#[test]
fn the_size_test_stops_counting_at_a_limit() {
    assert_eq!(graph_row_cap(0), 0);
    assert_eq!(graph_row_cap(800), 100);
    assert_eq!(graph_row_cap(i64::MAX), GRAPH_ROW_LIMIT);
}

/// Transactions as (graph, facts to toggle): a live fact is retracted, any
/// other is asserted. Graph 0 is ROOT.
type History = Vec<(usize, BTreeSet<(usize, usize)>)>;

fn history() -> impl Strategy<Value = History> {
    let facts = proptest::collection::btree_set((0..5_usize, 0..2_usize), 1..5);
    proptest::collection::vec((0..4_usize, facts), 1..25)
}

fn build(history: &History) -> (Store, Vec<i64>) {
    let mut store = Store::open_in_memory().unwrap();
    let mut graphs = vec![0];
    for i in 1..4 {
        graphs.push(store.graph_create(&format!("urn:graph:{i}")).unwrap());
    }
    let mut live: BTreeMap<usize, BTreeSet<(usize, usize)>> = BTreeMap::new();
    for (graph, facts) in history {
        let live = live.entry(*graph).or_default();
        let datums: Vec<Datum> = facts
            .iter()
            .map(|&(e, v)| {
                let op = if live.remove(&(e, v)) {
                    Op::Retract
                } else {
                    live.insert((e, v));
                    Op::Assert
                };
                datum(&store, e, v, op)
            })
            .collect();
        store
            .transact_to_graph(&datums, T, None, None, graphs[*graph])
            .unwrap();
    }
    (store, graphs)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Every cursor, for a random history, graph set and limit.
    #[test]
    fn both_reads_return_the_same_page(
        history in history(),
        wanted in proptest::sample::subsequence(vec![0_usize, 1, 2, 3], 0..=4),
        max_txs in 1..8_usize,
        back in 0..4_i64,
    ) {
        let (store, ids) = build(&history);
        let graphs: Vec<i64> = wanted.iter().map(|&i| ids[i]).collect();
        let latest = store.latest_tx_id().unwrap();
        let head = (latest - back).max(0);
        for since in 0..=latest {
            let counts = |read| store.tx_rows_by(read, since, max_txs, &graphs, head).unwrap();
            let expected = counts(PageRead::Log);
            prop_assert_eq!(&counts(PageRead::Graph), &expected);
            prop_assert_eq!(
                &store.tx_rows_through(since, max_txs, &graphs, head).unwrap(),
                &expected
            );
            let page = |read| {
                store
                    .changes_in_graphs_by(read, since, max_txs, Capture::OldAndNewValues, &graphs)
                    .unwrap()
                    .to_json()
            };
            let expected = page(PageRead::Log);
            prop_assert_eq!(&page(PageRead::Graph), &expected);
            let chosen = store
                .changes_in_graphs(since, max_txs, Capture::OldAndNewValues, &graphs)
                .unwrap()
                .to_json();
            prop_assert_eq!(&chosen, &expected);
        }
    }
}
