//! A writable-set-only mini: the board's primary graph is copied, its
//! provenance is a read-through reference. Primary queries answer locally like
//! home at the cut, reference reads route home or refuse typed, a reference
//! write refuses, merge-back round-trips, and the trimmed schema keeps an index
//! under every hot query plan.
use super::super::super::merge::{MergeBack, MergeMode, MergeRequest, merge_on_legacy};
use super::super::super::{MemberRole, MiniForkMember};
use super::super::{Answered, MaterializeSpec, MiniQuipu, materialize_on_legacy};
use super::DUPLICATE_ON_ACTIVE;
use crate::graph_catalog::{Budget, GraphSetCatalog, Route};
use crate::mini_quipu_refusal::Refusal;
use crate::schema::ROOT_GRAPH_IRI;
use crate::store::{AsOf, Datum};
use crate::types::{Op, Value};
use crate::{Store, sparql};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::cell::RefCell;
use std::path::PathBuf;

const BOARD: &str = "urn:board";
const PROV: &str = "urn:board-provenance";
const FROM: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2026-02-01T00:00:00Z";
const ITEM: &str = "urn:Item";
const STATUS: &str = "urn:status";
const BLOCKED_BY: &str = "urn:blockedBy";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

const READY: &str = "SELECT ?i FROM <urn:board> WHERE { ?i a <urn:Item> ; <urn:status> \"open\" . \
     FILTER NOT EXISTS { ?i <urn:blockedBy> ?b . ?b <urn:status> \"open\" } }";
const DEPENDENCY: &str = "SELECT ?b ?s FROM <urn:board> WHERE { <urn:i3> <urn:blockedBy> ?b . \
     ?b <urn:status> ?s }";
const SHOW: &str = "SELECT ?p ?o FROM <urn:board> WHERE { <urn:i2> ?p ?o }";

struct Fixture {
    _dir: tempfile::TempDir,
    home: Store,
    catalog: GraphSetCatalog,
    path: PathBuf,
}

fn datum(store: &Store, e: &str, a: &str, v: Value, at: &str, op: Op) -> Datum {
    Datum {
        entity: store.intern(e).unwrap(),
        attribute: store.intern(a).unwrap(),
        value: v,
        valid_from: at.into(),
        valid_to: None,
        op,
    }
}

fn reference(store: &Store, iri: &str) -> Value {
    Value::Ref(store.intern(iri).unwrap())
}

fn write(store: &mut Store, graph: &str, ds: Vec<Datum>, at: &str) {
    let g = store.committed_graph_id(graph).unwrap().unwrap();
    store
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, ds)], at, None, None))
        .unwrap();
}

/// A home board: i1 open, i2 open and blocked by i1, i3 blocked by the closed
/// i4 (so ready), and one provenance row per item. i1 also moved from
/// "draft" to "open", so the home carries history the mini does not copy.
fn fixture() -> Fixture {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let home_path = dir.path().join("home.db");
    let home_str = home_path.to_str().unwrap();
    {
        let store = Store::open(home_str).unwrap();
        store.graph_create(BOARD).unwrap();
        store.graph_create(PROV).unwrap();
    }
    Store::adopt(home_str).unwrap();
    let mut home = Store::open(home_str).unwrap();
    let s = &home;
    let mut board = Vec::new();
    for (item, status) in [
        ("urn:i1", "draft"),
        ("urn:i2", "open"),
        ("urn:i3", "open"),
        ("urn:i4", "closed"),
    ] {
        board.push(datum(
            s,
            item,
            RDF_TYPE,
            reference(s, ITEM),
            FROM,
            Op::Assert,
        ));
        board.push(datum(
            s,
            item,
            STATUS,
            Value::Str(status.into()),
            FROM,
            Op::Assert,
        ));
    }
    board.push(datum(
        s,
        "urn:i2",
        BLOCKED_BY,
        reference(s, "urn:i1"),
        FROM,
        Op::Assert,
    ));
    board.push(datum(
        s,
        "urn:i3",
        BLOCKED_BY,
        reference(s, "urn:i4"),
        FROM,
        Op::Assert,
    ));
    let prov: Vec<Datum> = ["urn:i1", "urn:i2", "urn:i3", "urn:i4"]
        .iter()
        .map(|item| {
            datum(
                s,
                item,
                "urn:recordedBy",
                Value::Str("seed".into()),
                FROM,
                Op::Assert,
            )
        })
        .collect();
    write(&mut home, BOARD, board, FROM);
    write(&mut home, PROV, prov, FROM);
    let s = &home;
    let moved = vec![
        datum(
            s,
            "urn:i1",
            STATUS,
            Value::Str("draft".into()),
            LATER,
            Op::Retract,
        ),
        datum(
            s,
            "urn:i1",
            STATUS,
            Value::Str("open".into()),
            LATER,
            Op::Assert,
        ),
    ];
    write(&mut home, BOARD, moved, LATER);
    let id = home.store_id().unwrap();
    let pin = Route {
        graph: ROOT_GRAPH_IRI.into(),
        file_id: "legacy".into(),
        store_id: id.clone(),
        log_epoch: home.log_epoch().unwrap(),
        generation: 1,
        policy: "policy-v1".into(),
    };
    let budget = Budget {
        max_owners: 1,
        queued_per_owner: 1,
        readers_per_owner: 1,
        max_queued: 1,
        max_connections: 8,
    };
    let graphs = vec![ROOT_GRAPH_IRI.into(), BOARD.into(), PROV.into()];
    let catalog = GraphSetCatalog::new(1, &id, vec![], budget, 64)
        .unwrap()
        .with_legacy_graphs(pin, graphs)
        .unwrap();
    let path = dir.path().join("mini.db");
    Fixture {
        _dir: dir,
        home,
        catalog,
        path,
    }
}

fn fork(f: &mut Fixture) -> MiniQuipu {
    let spec = MaterializeSpec {
        name: "agent-a".into(),
        members: vec![
            MiniForkMember {
                iri: BOARD.into(),
                role: MemberRole::Writable,
            },
            MiniForkMember {
                iri: PROV.into(),
                role: MemberRole::Reference,
            },
        ],
        created_at: FROM.into(),
        base_row_budget: 10_000,
    };
    materialize_on_legacy(&f.catalog, &mut f.home, &spec, &f.path).unwrap()
}

/// SELECT rows with every term rendered, so answers compare across stores
/// whose term ids differ.
fn answer(store: &Store, query: &str) -> Vec<Vec<(String, String)>> {
    let result = sparql::query(store, query).unwrap();
    let mut rows: Vec<Vec<(String, String)>> = result
        .rows()
        .iter()
        .map(|row| {
            let mut row: Vec<(String, String)> = row
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        crate::rdf::value_to_term(store, v).unwrap().to_string(),
                    )
                })
                .collect();
            row.sort();
            row
        })
        .collect();
    rows.sort();
    rows
}

fn facts_in(store: &Store, graph: &str) -> i64 {
    let g = store.committed_graph_id(graph).unwrap().unwrap();
    store
        .conn
        .query_row("SELECT count(*) FROM facts WHERE g = ?1", [g], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_writable_only_fork_answers_primary_queries_like_home() {
    let mut f = fixture();
    let mini = fork(&mut f);
    for query in [READY, DEPENDENCY, SHOW] {
        let local = answer(mini.store(), query);
        assert!(!local.is_empty(), "{query}");
        assert_eq!(local, answer(&f.home, query), "{query}");
    }
    let ready = answer(mini.store(), READY);
    assert!(format!("{ready:?}").contains("urn:i3"), "{ready:?}");
    assert!(!format!("{ready:?}").contains("urn:i2"), "{ready:?}");
    // The reference member is recorded but none of its rows is copied.
    assert_eq!(facts_in(mini.store(), PROV), 0);
    assert!(facts_in(&f.home, PROV) > 0);
    assert_eq!(mini.entry().references[0].iri, PROV);
    let g = mini.store().committed_graph_id(PROV).unwrap().unwrap();
    let recorded: i64 = mini
        .store()
        .conn
        .query_row(
            "SELECT count(*) FROM mini_quipu_references WHERE g = ?1",
            [g],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recorded, 1);
}

#[test]
fn a_read_through_member_routes_home_or_refuses_and_is_never_empty() {
    let mut f = fixture();
    let mini = fork(&mut f);
    let current = AsOf {
        tx: None,
        valid_at: None,
    };
    let err = mini.member_rows_as_of(PROV, &current, None).unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::ReadThroughAtHome));
    let text = err.to_string();
    assert!(
        text.contains("read-through-at-home") && text.contains(PROV),
        "{text}"
    );
    assert!(
        text.contains(&f.home.store_id().unwrap()),
        "names home: {text}"
    );
    // A local position at the head is no answer from the empty copy either.
    let head = AsOf {
        tx: Some(mini.store().latest_tx_id().unwrap()),
        valid_at: None,
    };
    let err = mini.member_rows_as_of(PROV, &head, None).unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::ReadThroughAtHome));
    let cut = mini.home_route().cut;
    // Home writes after the cut never leak into a routed answer.
    let s = &f.home;
    let late = vec![datum(
        s,
        "urn:i9",
        "urn:recordedBy",
        Value::Str("late".into()),
        LATER,
        Op::Assert,
    )];
    write(&mut f.home, PROV, late, LATER);
    let expected = super::super::history::rows(
        &f.home,
        PROV,
        &AsOf {
            tx: Some(cut),
            valid_at: None,
        },
    )
    .unwrap();
    assert_eq!(expected.len(), 4);
    for as_of in [&current, &head] {
        match mini.member_rows_as_of(PROV, as_of, Some(&f.home)).unwrap() {
            Answered::Home(rows) => assert_eq!(rows, expected),
            other @ Answered::Local(_) => panic!("read-through answered locally: {other:?}"),
        }
    }
    // The writable primary still answers locally.
    assert!(matches!(
        mini.member_rows_as_of(BOARD, &current, Some(&f.home)).unwrap(),
        Answered::Local(rows) if !rows.is_empty()
    ));
}

#[test]
fn a_write_to_a_read_through_member_refuses_with_nothing_written() {
    let mut f = fixture();
    let mut mini = fork(&mut f);
    let head = mini.store().latest_tx_id().unwrap();
    let d = datum(
        mini.store(),
        "urn:i1",
        "urn:recordedBy",
        Value::Str("x".into()),
        LATER,
        Op::Assert,
    );
    let err = mini
        .transact(PROV, std::slice::from_ref(&d), LATER, None)
        .unwrap_err();
    assert!(
        err.to_string().contains("X6 read-only-reference-member"),
        "{err}"
    );
    let err = mini
        .transact_graphs(
            &[(BOARD, vec![d.clone()]), (PROV, vec![d.clone()])],
            LATER,
            None,
        )
        .unwrap_err();
    assert!(err.to_string().contains("X6"), "{err}");
    // The SQL backstop refuses on the file's ordinary pipeline too.
    let g = mini.store().committed_graph_id(PROV).unwrap().unwrap();
    let err = mini
        .store
        .transact_to_graph(&[d], LATER, None, None, g)
        .unwrap_err();
    assert!(err.to_string().contains("X6"), "{err}");
    assert_eq!(mini.store().latest_tx_id().unwrap(), head);
    assert_eq!(facts_in(mini.store(), PROV), 0);
}

#[test]
fn a_writable_only_fork_merges_back_and_leaves_the_reference_alone() {
    let mut f = fixture();
    let mut mini = fork(&mut f);
    let prov_before = facts_in(&f.home, PROV);
    let s = mini.store();
    let edit = vec![
        datum(
            s,
            "urn:i2",
            STATUS,
            Value::Str("open".into()),
            LATER,
            Op::Retract,
        ),
        datum(
            s,
            "urn:i2",
            STATUS,
            Value::Str("closed".into()),
            LATER,
            Op::Assert,
        ),
    ];
    mini.transact(BOARD, &edit, LATER, None).unwrap();
    drop(mini);
    let request = MergeRequest {
        name: "agent-a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: LATER,
        actor: Some("applier"),
    };
    let merged = merge_on_legacy(&f.catalog, &mut f.home, &f.path, &request).unwrap();
    assert!(matches!(merged, MergeBack::Merged(_)), "{merged:?}");
    let show = answer(&f.home, SHOW);
    let rendered = format!("{show:?}");
    assert!(rendered.contains("closed"), "{show:?}");
    assert!(!rendered.contains("open"), "{show:?}");
    assert_eq!(facts_in(&f.home, PROV), prov_before);
}

thread_local! {
    static TRACED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn trace(event: TraceEvent<'_>) {
    if let TraceEvent::Stmt(statement, _) = event
        && let Some(sql) = statement.expanded_sql()
    {
        TRACED.with(|t| t.borrow_mut().push(sql));
    }
}

/// Every SQL statement over `facts` that answering `query` ran.
fn statements(store: &Store, query: &str) -> Vec<String> {
    TRACED.with(|t| t.borrow_mut().clear());
    store
        .conn
        .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(trace));
    let _ = answer(store, query);
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    TRACED
        .with(RefCell::take)
        .into_iter()
        .filter(|sql| {
            sql.contains("facts") && sql.trim_start().to_uppercase().starts_with("SELECT")
        })
        .collect()
}

/// `EXPLAIN QUERY PLAN` detail lines, or `None` for a statement that cannot
/// be re-planned on its own (one that read a temp table since dropped).
fn plan(store: &Store, sql: &str) -> Option<Vec<String>> {
    let mut stmt = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .ok()?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(3)).ok()?;
    rows.collect::<std::result::Result<Vec<_>, _>>().ok()
}

fn indexes(store: &Store) -> Vec<String> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='facts' ORDER BY name",
        )
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Scans that walk a table rather than an index.
fn table_scans(plan: &[String]) -> usize {
    plan.iter()
        .filter(|d| d.starts_with("SCAN ") && !d.contains("INDEX") && !d.contains("CONSTANT ROW"))
        .count()
}

#[test]
fn the_trimmed_mini_schema_keeps_an_index_under_every_hot_query() {
    let mut f = fixture();
    let mini = fork(&mut f);
    let names = indexes(mini.store());
    for gone in DUPLICATE_ON_ACTIVE {
        assert!(!names.iter().any(|n| n == gone), "{gone} in {names:?}");
    }
    for kept in [
        "idx_geav",
        "idx_current_aev",
        "idx_current_g",
        "idx_active_vge",
        "idx_aevt",
        "idx_vaet",
    ] {
        assert!(
            names.iter().any(|n| n == kept),
            "{kept} missing from {names:?}"
        );
    }
    // Every copied row is current: the trimmed index really was a duplicate.
    let closed: i64 = mini
        .store()
        .conn
        .query_row(
            "SELECT count(*) FROM facts WHERE op != 1 OR valid_to IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(closed, 0);
    // Opening the file again runs the store migrations; they do not rebuild it.
    let entry = mini.entry().clone();
    drop(mini);
    let mini = MiniQuipu::open(&f.path, &entry).unwrap();
    assert_eq!(indexes(mini.store()), names);
    // EXPLAIN every facts statement of the hot queries on the trimmed file,
    // then again with the duplicate restored: no plan loses its index.
    let traced: Vec<(&str, Vec<String>)> = [READY, DEPENDENCY, SHOW]
        .iter()
        .map(|q| (*q, statements(mini.store(), q)))
        .collect();
    let trimmed: Vec<Vec<Option<Vec<String>>>> = traced
        .iter()
        .map(|(_, sqls)| sqls.iter().map(|sql| plan(mini.store(), sql)).collect())
        .collect();
    mini.store()
        .conn
        .execute_batch(
            "CREATE INDEX idx_current_gea ON facts(g, e, a, v) WHERE op = 1 AND valid_to IS NULL",
        )
        .unwrap();
    for ((query, sqls), plans) in traced.iter().zip(&trimmed) {
        let mut indexed = false;
        for (sql, trimmed) in sqls.iter().zip(plans) {
            let Some(trimmed) = trimmed else { continue };
            let full = plan(mini.store(), sql).unwrap();
            assert!(
                table_scans(trimmed) <= table_scans(&full),
                "{query}\n{sql}\ntrimmed {trimmed:?}\nfull {full:?}"
            );
            indexed |= trimmed.iter().any(|d| d.contains("INDEX"));
        }
        assert!(
            indexed,
            "no hot statement of {query} used an index: {sqls:?}"
        );
    }
}

/// The trimmed file is the mini; a home never skips the index.
#[test]
fn a_home_keeps_every_partial_index() {
    let mut f = fixture();
    let _mini = fork(&mut f);
    let names = indexes(&f.home);
    for name in DUPLICATE_ON_ACTIVE {
        assert!(
            names.iter().any(|n| n == name),
            "{name} missing from {names:?}"
        );
    }
}
