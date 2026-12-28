//! Scalar counts and row scans must agree on the identity of a triple.
use super::*;
use crate::Value;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

const TRIPLE: &str = "ex:Twin ex:link ex:Late .";
const LAYERS: &str = "FROM ex:cold FROM ex:ice";

fn count(store: &Store, dataset: &str) -> i64 {
    let query = format!(
        "{PREFIX}SELECT (COUNT(*) AS ?n) (COUNT(?o) AS ?objects) {dataset} WHERE {{ ?s ?p ?o }}"
    );
    let ctx = TemporalContext {
        row_cap: Some(1),
        ..TemporalContext::default()
    };
    let result = query_temporal(store, &query, &ctx).unwrap();
    let row = &result.rows()[0];
    assert_eq!(row["n"], row["objects"]);
    let Value::Int(n) = &row["n"] else {
        panic!("expected integer count")
    };
    *n
}

fn check_count(store: &Store, dataset: &str, expected: usize) {
    let query = format!("SELECT ?s ?p ?o {dataset} WHERE {{ ?s ?p ?o }}");
    let visible = rows(store, &query);
    assert_eq!(visible.len(), expected, "{visible:?}");
    assert_eq!(count(store, dataset), i64::try_from(visible.len()).unwrap());
}

#[test]
fn count_tracks_the_current_dictionaries_without_reopening() {
    let files = Layered::new("ex:m ex:id 1 .", TRIPLE, TRIPLE);
    let store = files.open();
    assert_eq!(store.lookup("http://example.org/Twin").unwrap(), None);
    check_count(&store, LAYERS, 1);

    files.write("main.db", "warm", TRIPLE);
    let all = "FROM ex:cold FROM ex:ice FROM ex:warm";
    check_count(&store, all, 1);
    check_count(&files.open(), all, 1);

    // Distinct objects still contribute to a scalar result under row_cap=1.
    files.write("main.db", "warm", "ex:Twin ex:link ex:Other .");
    check_count(&store, all, 2);
    check_count(&store, LAYERS, 1);
}

#[cfg(unix)]
#[test]
fn routed_graphs_share_one_term_even_when_home_lacks_it() {
    use crate::store::composition::{CompositionPool, Mount};

    let files = Layered::new("ex:m ex:id 1 .", TRIPLE, TRIPLE);
    let pool = CompositionPool::new(&files.path("main.db"), 1, 2).unwrap();
    let mut checkout = pool.checkout().unwrap();
    let mut mounts = Vec::new();
    let mut selected = Vec::new();
    for (file, graph, alias) in [("one.db", "cold", "set0"), ("two.db", "ice", "set1")] {
        let path = files.path(file);
        let member = Store::open(&path).unwrap();
        let id = member
            .lookup(&format!("http://example.org/{graph}"))
            .unwrap()
            .unwrap();
        mounts.push(Mount {
            store_id: file.into(),
            alias: alias.into(),
            path,
        });
        selected.push((alias.into(), vec![id], None));
    }
    checkout.begin(&mounts).unwrap();
    checkout.compose(&[], &selected).unwrap();
    let store = checkout.take_store();
    assert!(store.alias_view);
    assert_eq!(store.lookup("http://example.org/Twin").unwrap(), None);
    let ids = store.lookup_all("http://example.org/Twin").unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(store.canonical_id(ids[1]).unwrap(), ids[0]);
    check_count(&store, LAYERS, 1);
    checkout.restore(store);
}

#[test]
fn local_count_uses_one_covering_statement_independent_of_row_count() {
    thread_local! {
        static STATEMENTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }
    let files = Layered::new(TRIPLE, TRIPLE, TRIPLE);
    let measure = |expected| {
        let store = Store::open(&files.path("main.db")).unwrap();
        STATEMENTS.set((0, 0));
        store.conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|event| {
                if let TraceEvent::Stmt(_, sql) = event {
                    let (total, covering) = STATEMENTS.get();
                    let indexed = sql.contains("INDEXED BY idx_geav")
                        && sql.contains("INDEXED BY idx_current_g");
                    STATEMENTS.set((total + 1, covering + usize::from(indexed)));
                }
            }),
        );
        assert_eq!(count(&store, "FROM ex:live"), expected);
        store.conn.trace_v2(TraceEventCodes::empty(), None);
        STATEMENTS.get()
    };
    let small = measure(1);
    assert_eq!(small.1, 1);
    files.write_many("main.db", "live", 100);
    assert_eq!(measure(101), small);
}
