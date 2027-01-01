//! Pages under a budget lose nothing, repeat nothing and end on transaction
//! boundaries; a transaction over the budget is read in batches, never whole.

use super::*;
use crate::store::Datum;
use crate::store::changes::member::MemberSpec;
use crate::types::Op;

const T: &str = "2026-10-24T00:00:00Z";
const BOARD: &str = "urn:graph:board";
const HUGE: PageBudget = PageBudget {
    rows: usize::MAX,
    bytes: usize::MAX,
};

fn datum(store: &Store, entity: &str, attribute: &str, value: Value, op: Op) -> Datum {
    Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern(attribute).unwrap(),
        value,
        valid_from: T.into(),
        valid_to: None,
        op,
    }
}

/// One transaction of `rows` facts in `graph`; every tenth entity is `picked`.
fn fill(store: &mut Store, graph: i64, tag: &str, rows: usize, value: &str) -> i64 {
    let datums: Vec<Datum> = (0..rows)
        .map(|i| {
            let (attribute, value) = if i % 10 == 0 {
                ("urn:p:set", "picked".to_string())
            } else {
                ("urn:p:title", format!("{value}{i}"))
            };
            let entity = format!("urn:{tag}:{i}");
            datum(store, &entity, attribute, Value::Str(value), Op::Assert)
        })
        .collect();
    store
        .transact_to_graph(&datums, T, Some("loader"), None, graph)
        .unwrap()
}

/// Ten transactions of uneven size over two graphs, one of them retracting.
fn mixed() -> (Store, i64) {
    let mut store = Store::open_in_memory().unwrap();
    let board = store.graph_create(BOARD).unwrap();
    for (i, rows) in [3, 40, 7, 1, 90, 12, 12, 30, 2].into_iter().enumerate() {
        let graph = if i % 3 == 0 { board } else { 0 };
        fill(&mut store, graph, &format!("t{i}"), rows, "v");
    }
    let gone: Vec<Datum> = (1..6)
        .map(|i| {
            let (entity, value) = (format!("urn:t1:{i}"), Value::Str(format!("v{i}")));
            datum(&store, &entity, "urn:p:title", value, Op::Retract)
        })
        .collect();
    store.transact(&gone, T, None, None).unwrap();
    (store, board)
}

/// Read from the beginning to the end under `budget`, as a consumer does.
/// Returns the records, and how many oversized transactions were met.
fn read_all(
    store: &Store,
    max_txs: usize,
    scope: &PageScope,
    budget: PageBudget,
) -> (Vec<Json>, usize) {
    let (mut all, mut cursor, mut oversized) = (Vec::new(), 0, 0);
    for _ in 0..1_000 {
        let page = match store.changes_page(cursor, max_txs, scope, budget).unwrap() {
            BoundedPage::Page(page) => {
                let bytes: usize = page.records.iter().map(|r| r.to_string().len()).sum();
                assert!(page.records.len() <= budget.rows, "{}", page.records.len());
                assert!(bytes <= budget.bytes, "{bytes}");
                all.extend(page.records.iter().cloned());
                page
            }
            BoundedPage::Oversized(mut tx) => {
                oversized += 1;
                assert!(tx.page.records.is_empty());
                let before = all.len();
                while let Some(records) = tx.reader.next_batch(store).unwrap() {
                    assert!(records.len() <= BATCH_ROWS);
                    assert!(records.iter().all(|r| r["tx"] == tx.page.next_tx));
                    all.extend(records);
                }
                let bytes: usize = all[before..].iter().map(|r| r.to_string().len()).sum();
                assert!(all.len() - before > budget.rows || bytes > budget.bytes);
                tx.page
            }
        };
        assert_eq!(page.since, cursor);
        if page.next_tx == cursor {
            return (all, oversized);
        }
        // The cursor is the last transaction delivered, never one cut off.
        if let Some(last) = all.last().filter(|_| scope.member.is_none()) {
            assert_eq!(last["tx"], page.next_tx);
        }
        cursor = page.next_tx;
    }
    panic!("the reader never reached the end");
}

#[test]
fn paging_under_any_budget_delivers_the_same_records_once() {
    let (store, board) = mixed();
    let spec = MemberSpec::parse("<urn:p:set> \"picked\"").unwrap();
    let member = store.member_condition(&spec).unwrap();
    assert!(member.is_some());
    let title = store.lookup("urn:p:title").unwrap().unwrap();
    let titles = TermScope {
        attributes: Some(vec![title]),
        entities: None,
    };
    let mut met = (0, 0);
    for capture in [
        Capture::NewValues,
        Capture::OldAndNewValues,
        Capture::NewRow,
    ] {
        for graph in [None, Some(0), Some(board)] {
            for (terms, member) in [
                (TermScope::default(), None),
                (titles.clone(), None),
                (TermScope::default(), member.clone()),
            ] {
                let scope = PageScope {
                    capture,
                    graph,
                    terms,
                    member,
                };
                let whole = store.changes_unbounded(0, 1_000, &scope).unwrap().records;
                assert!(!whole.is_empty());
                for max_txs in [1, 3, 1_000] {
                    for (rows, bytes) in [
                        (1, usize::MAX),
                        (40, usize::MAX),
                        (41, 9_000),
                        (usize::MAX, 1),
                        (usize::MAX, 20_000),
                    ] {
                        let budget = PageBudget { rows, bytes };
                        let (read, oversized) = read_all(&store, max_txs, &scope, budget);
                        assert_eq!(read, whole, "{scope:?} {max_txs} {budget:?}");
                        if oversized > 0 {
                            met.0 += 1;
                        } else {
                            met.1 += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(met.0 > 0 && met.1 > 0, "both outcomes are covered: {met:?}");
}

#[test]
fn a_page_ends_before_the_transaction_that_does_not_fit() {
    let mut store = Store::open_in_memory().unwrap();
    let txs: Vec<i64> = (0..3)
        .map(|i| fill(&mut store, 0, &format!("t{i}"), 4, "v"))
        .collect();
    let scope = PageScope::all(Capture::NewValues);
    let page = |since, rows, bytes| {
        let budget = PageBudget { rows, bytes };
        match store.changes_page(since, 100, &scope, budget).unwrap() {
            BoundedPage::Page(page) => (page.next_tx, page.records.len()),
            BoundedPage::Oversized(tx) => (tx.page.next_tx, 0),
        }
    };
    // The budget is inclusive: 8 rows hold two transactions, 7 only one.
    assert_eq!(page(0, 8, usize::MAX), (txs[1], 8));
    assert_eq!(page(0, 7, usize::MAX), (txs[0], 4));
    assert_eq!(page(txs[1], 8, usize::MAX), (txs[2], 4));
    // Exactly the budget alone is a page; one row more than it is not.
    assert_eq!(page(0, 4, usize::MAX), (txs[0], 4));
    assert_eq!(page(0, 3, usize::MAX), (txs[0], 0));
    let first = store.changes_unbounded(0, 1, &scope).unwrap().records;
    let bytes: usize = first.iter().map(|r| r.to_string().len()).sum();
    assert_eq!(page(0, 100, bytes), (txs[0], 4));
    assert_eq!(page(0, 100, bytes - 1), (txs[0], 0));
}

#[test]
fn a_large_transaction_is_read_in_batches_numbered_through() {
    let mut store = Store::open_in_memory().unwrap();
    let big = fill(&mut store, 0, "big", 1_750, "v");
    let scope = PageScope::all(Capture::OldAndNewValues);
    let BoundedPage::Oversized(mut tx) = store
        .changes_page(
            0,
            100,
            &scope,
            PageBudget {
                rows: 1_000,
                bytes: usize::MAX,
            },
        )
        .unwrap()
    else {
        panic!("1,750 rows are over a budget of 1,000");
    };
    // Commits after the page was read, one closing a fact of this transaction,
    // do not disturb it.
    fill(&mut store, 0, "later", 5, "v");
    let gone = datum(
        &store,
        "urn:big:9",
        "urn:p:title",
        Value::Str("v9".into()),
        Op::Retract,
    );
    store.transact(&[gone], T, None, None).unwrap();
    let (mut records, mut batches) = (Vec::new(), 0);
    while let Some(batch) = tx.reader.next_batch(&store).unwrap() {
        batches += 1;
        records.extend(batch);
    }
    assert!(tx.reader.is_done());
    assert_eq!(batches, 4);
    assert_eq!(records.len(), 1_750);
    for (i, record) in records.iter().enumerate() {
        assert_eq!(record["sequence"], i);
        assert_eq!(record["tx"], big);
        assert_eq!(record["actor"], "loader");
        assert_eq!(record["entity"], format!("urn:big:{i}"));
    }
}

/// Large values and `new_row` states fill a batch long before its rows do.
#[test]
fn a_batch_is_bounded_in_bytes_for_values_and_for_row_states() {
    let mut store = Store::open_in_memory().unwrap();
    let wide = "x".repeat(300_000);
    let values = fill(&mut store, 0, "wide", 12, &wide);
    // One entity with 2,000 facts: 2,000 records, each carrying all of them.
    let facts: Vec<Datum> = (0..2_000)
        .map(|i| {
            let value = Value::Str(format!("value {i}"));
            datum(&store, "urn:hub", &format!("urn:p:{i}"), value, Op::Assert)
        })
        .collect();
    let rows = store.transact(&facts, T, None, None).unwrap();
    for (since, tx, capture, largest) in [
        (0, values, Capture::NewValues, 301_000),
        (values, rows, Capture::NewRow, 80_000),
    ] {
        let budget = PageBudget {
            rows: 10,
            bytes: 1_000_000,
        };
        let BoundedPage::Oversized(mut over) = store
            .changes_page(since, 1, &PageScope::all(capture), budget)
            .unwrap()
        else {
            panic!("transaction {tx} is over the budget");
        };
        let first = over.reader.next_batch(&store).unwrap().unwrap();
        let bytes: usize = first.iter().map(|r| r.to_string().len()).sum();
        assert!(bytes >= BATCH_BYTES, "{bytes}");
        assert!(bytes <= BATCH_BYTES + largest, "{bytes}");
        assert!(!over.reader.is_done());
    }
}

/// A condition only reading can evaluate: many candidates, few records. The
/// budget counts what the page holds, so this is a page.
#[test]
fn a_member_page_counts_admitted_records_only() {
    let mut store = Store::open_in_memory().unwrap();
    let tx = fill(&mut store, 0, "big", 1_200, "v");
    let spec = MemberSpec::parse("<urn:p:set> \"picked\"").unwrap();
    let scope = PageScope {
        member: store.member_condition(&spec).unwrap(),
        ..PageScope::all(Capture::NewValues)
    };
    let read = |rows| {
        let budget = PageBudget {
            rows,
            bytes: usize::MAX,
        };
        store.changes_page(0, 100, &scope, budget).unwrap()
    };
    let BoundedPage::Page(page) = read(120) else {
        panic!("120 admitted records fit");
    };
    assert_eq!((page.records.len(), page.next_tx), (120, tx));
    assert_eq!(page.records[119]["sequence"], 119);
    assert!(matches!(read(119), BoundedPage::Oversized(t) if t.page.next_tx == tx));
}

/// A batch belongs to the history its page named. When that changes, the rest
/// is refused: a spliced transaction would be acknowledged as a whole one.
#[test]
fn a_changed_history_stops_the_read() {
    let mut store = Store::open_in_memory().unwrap();
    fill(&mut store, 0, "big", 1_200, "v");
    let scope = PageScope::all(Capture::NewValues);
    let budget = PageBudget {
        rows: 100,
        bytes: usize::MAX,
    };
    let BoundedPage::Oversized(mut tx) = store.changes_page(0, 1, &scope, budget).unwrap() else {
        panic!("1,200 rows are over a budget of 100");
    };
    assert_eq!(tx.reader.next_batch(&store).unwrap().unwrap().len(), 500);
    store.mint_log_epoch("test").unwrap();
    let error = tx.reader.next_batch(&store).unwrap_err();
    assert!(matches!(error, Error::CannotVerify(_)), "{error}");
}

/// The batch walks the transaction index in order. A sort would read the whole
/// transaction for every batch of it.
#[test]
fn a_batch_reads_the_transaction_index_without_sorting() {
    let store = Store::open_in_memory().unwrap();
    let filtered = TermScope {
        attributes: Some(vec![1, 2]),
        entities: Some(vec![3]),
    };
    for graphs in [None, Some(&[0_i64][..]), Some(&[1, 2][..])] {
        for terms in [&TermScope::default(), &filtered] {
            let plan: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {}", batch_sql(graphs, terms)))
                .unwrap()
                .query_map(params![1, 0], |r| r.get(3))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            let plan = plan.join(" | ");
            assert!(plan.contains("idx_tx (tx=? AND rowid>?)"), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }
}

#[test]
fn an_unlimited_budget_is_the_plain_page() {
    let (store, board) = mixed();
    for graph in [None, Some(board)] {
        let scope = PageScope {
            graph,
            ..PageScope::all(Capture::NewRow)
        };
        let BoundedPage::Page(page) = store.changes_page(0, 4, &scope, HUGE).unwrap() else {
            panic!("nothing is over an unlimited budget");
        };
        let plain = store.changes_after(0, 4, Capture::NewRow, graph).unwrap();
        assert_eq!(page.to_json(), plain.to_json());
    }
}
