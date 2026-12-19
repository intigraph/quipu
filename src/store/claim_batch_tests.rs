//! Differential check: buffered claim inserts leave exactly the store that one
//! statement per claim left — facts and history row for row, the lexical,
//! entity and substring index contents, and the reads that depend on them.
use super::EAGER;
use crate::{Datum, Op, Store, Value};
use serde_json::json;

const NS: &str = "https://example.org/";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const COMMENT: &str = "http://www.w3.org/2000/01/rdf-schema#comment";

fn datum(store: &Store, e: &str, a: &str, value: Value, op: Op, at: &str) -> Datum {
    Datum {
        entity: store.intern(&format!("{NS}{e}")).unwrap(),
        attribute: store.intern(a).unwrap(),
        value,
        valid_from: at.into(),
        valid_to: None,
        op,
    }
}

fn s(text: &str) -> Value {
    Value::Str(text.into())
}

fn r(store: &Store, e: &str) -> Value {
    Value::Ref(store.intern(&format!("{NS}{e}")).unwrap())
}

/// Every write shape the staging loop distinguishes: fresh claims, duplicates
/// within one batch, several values per pair, a second source re-claiming a
/// present fact, retract-then-assert of the same triple, a source-scoped
/// retraction, a named graph, and real episodes with entity documents.
fn corpus(store: &mut Store) {
    const T1: &str = "2026-12-01T00:00:00Z";
    const T2: &str = "2026-12-02T00:00:00Z";
    const T3: &str = "2026-12-03T00:00:00Z";
    let comment = |st: &Store, e: &str, text: &str, op, at| datum(st, e, COMMENT, s(text), op, at);
    let label = |st: &Store, e: &str, text: &str, op, at| datum(st, e, LABEL, s(text), op, at);
    let next = format!("{NS}next");
    let first = vec![
        label(store, "alpha", "Alpha release train", Op::Assert, T1),
        label(store, "alpha", "Alpha release train", Op::Assert, T1),
        comment(store, "alpha", "first comment", Op::Assert, T1),
        comment(store, "alpha", "second comment", Op::Assert, T1),
        label(store, "beta", "Beta workflow", Op::Assert, T1),
        datum(store, "beta", &next, r(store, "alpha"), Op::Assert, T1),
        label(store, "gamma", "Gamma\0nul label", Op::Assert, T1),
    ];
    store
        .transact(&first, T1, None, Some("producer-a"))
        .unwrap();
    for name in ["alpha", "beta", "gamma"] {
        let id = store.lookup(&format!("{NS}{name}")).unwrap().unwrap();
        store.refresh_entity_lexical(id, false).unwrap();
    }
    let second = vec![
        label(store, "alpha", "Alpha release train", Op::Assert, T2),
        label(store, "delta", "Delta observation", Op::Assert, T2),
        datum(store, "delta", &next, r(store, "beta"), Op::Assert, T2),
    ];
    store
        .transact(&second, T2, None, Some("producer-b"))
        .unwrap();
    let third = vec![
        comment(store, "alpha", "first comment", Op::Retract, T3),
        comment(store, "alpha", "first comment", Op::Assert, T3),
        label(store, "beta", "Beta workflow", Op::Retract, T3),
        label(store, "beta", "Beta workflow renamed", Op::Assert, T3),
        comment(store, "gamma", "added after retraction", Op::Assert, T3),
        label(store, "delta", "Delta observation", Op::Retract, T3),
    ];
    store
        .transact(&third, T3, None, Some("producer-a"))
        .unwrap();
    let scoped = vec![label(
        store,
        "alpha",
        "Alpha release train",
        Op::Retract,
        T3,
    )];
    store
        .transact_to_graph_scoped(&scoped, T3, None, Some("producer-b"), 0, Some("producer-b"))
        .unwrap();
    let graph = store.intern(&format!("{NS}graph/overlay")).unwrap();
    let overlay = vec![
        label(store, "alpha", "Alpha overlay", Op::Assert, T3),
        label(store, "epsilon", "Epsilon overlay only", Op::Assert, T3),
    ];
    store
        .transact_to_graph(&overlay, T3, None, Some("producer-c"), graph)
        .unwrap();
    for n in 0..3 {
        // A fixed provenance time: both runs must write identical rows.
        let episode: crate::episode::Episode = serde_json::from_value(
            json!({"name": format!("delivery-{n}"), "graph": format!("{NS}graph/github"),
            "source": "github:workflow_run.completed", "nodes": [
                {"name": format!("run-{n}"), "type": "WorkflowRun",
                 "description": format!("workflow run {n} for example/project"),
                 "properties": {"status": "completed", "attempt": n}},
                {"name": "repo", "type": "Repository", "description": "example/project"}],
            "edges": [{"source": format!("run-{n}"), "target": "repo", "relation": "inRepository"}]}),
        )
        .unwrap();
        crate::episode::ingest_episode(store, &episode, T3, NS).unwrap();
    }
}

fn indexed_store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns(NS);
    store.search_config_mut().keyword = true;
    store.initialize_lexical_index().unwrap();
    while !store.backfill_lexical_batch(1_000).unwrap().complete {}
    store.initialize_substring_index().unwrap();
    while !store.backfill_substring_batch(1_000).unwrap().complete {}
    store
}

fn rows(store: &Store, sql: &str) -> Vec<String> {
    let mut stmt = store.conn.prepare(sql).unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |row| {
        (0..width)
            .map(|i| {
                row.get::<_, rusqlite::types::Value>(i)
                    .map(|v| format!("{v:?}"))
            })
            .collect::<rusqlite::Result<Vec<_>>>()
            .map(|cells| cells.join("|"))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

fn snapshot(store: &Store) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = [
        "SELECT rowid,e,a,v,g,tx,valid_from,valid_to,op,retracted_tx FROM facts ORDER BY rowid",
        "SELECT id,source FROM transactions ORDER BY id",
        "SELECT rowid,* FROM lexical_fts ORDER BY rowid",
        "SELECT * FROM lexical_progress",
        "SELECT * FROM entity_lexical_documents ORDER BY entity_id,graph_id",
        "SELECT rowid,text,exact_text FROM substring_fts ORDER BY rowid",
        "SELECT * FROM substring_facts ORDER BY fact_id",
        "SELECT * FROM substring_progress",
    ]
    .into_iter()
    .map(|sql| (sql.to_owned(), rows(store, sql)))
    .collect();
    for query in ["alpha", "workflow", "comment", "observation", "example"] {
        let hits = store.keyword_search(query, 20, None, None).unwrap();
        let hits = hits.iter().map(|h| format!("{h:?}")).collect();
        out.push((format!("keyword {query}"), hits));
    }
    for sparql in [
        "SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o",
        "SELECT ?g ?s ?o WHERE { GRAPH ?g { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?o } } ORDER BY ?g ?s ?o",
        "SELECT ?s WHERE { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?l FILTER(CONTAINS(?l, \"elease\")) } ORDER BY ?s",
    ] {
        let crate::sparql::QueryResult::Select { rows, .. } =
            crate::sparql::query(store, sparql).unwrap()
        else {
            panic!("SELECT expected");
        };
        let rows = rows
            .into_iter()
            .map(|row| {
                format!(
                    "{:?}",
                    row.into_iter()
                        .collect::<std::collections::BTreeMap<_, _>>()
                )
            })
            .collect();
        out.push((sparql.to_owned(), rows));
    }
    out
}

fn run(eager: bool) -> Vec<(String, Vec<String>)> {
    EAGER.with(|e| e.set(eager));
    let mut store = indexed_store();
    corpus(&mut store);
    EAGER.with(|e| e.set(false));
    for check in ["lexical_fts", "substring_fts"] {
        store
            .conn
            .execute(
                &format!("INSERT INTO {check}({check}) VALUES('integrity-check')"),
                [],
            )
            .unwrap();
    }
    snapshot(&store)
}

#[test]
fn buffered_claims_match_one_statement_per_claim() {
    let eager = run(true);
    let buffered = run(false);
    let facts = &buffered[0].1;
    let solutions = buffered
        .iter()
        .find(|(k, _)| k.contains("CONTAINS"))
        .unwrap();
    assert!(!solutions.1.is_empty(), "substring read returned nothing");
    assert!(facts.len() > 40, "corpus too small: {} facts", facts.len());
    assert!(
        buffered
            .iter()
            .any(|(k, v)| k.starts_with("keyword") && !v.is_empty()),
        "keyword reads returned nothing"
    );
    for ((name, before), (_, after)) in eager.iter().zip(&buffered) {
        assert_eq!(before, after, "{name} differs");
    }
}

thread_local! {
    static CLAIM_STATEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_claim_statements(sql: &str) {
    if sql.starts_with("INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op)") {
        CLAIM_STATEMENTS.with(|c| c.set(c.get() + 1));
    }
}

#[allow(deprecated)]
fn claim_statements(eager: bool) -> usize {
    let mut store = indexed_store();
    EAGER.with(|e| e.set(eager));
    CLAIM_STATEMENTS.with(|c| c.set(0));
    store.conn.trace(Some(count_claim_statements));
    corpus(&mut store);
    store.conn.trace(None);
    EAGER.with(|e| e.set(false));
    CLAIM_STATEMENTS.with(std::cell::Cell::get)
}

#[test]
fn buffered_claims_cut_claim_statements() {
    let (eager, buffered) = (claim_statements(true), claim_statements(false));
    // One statement per staging pass plus one per closing retraction, rather
    // than one per claim. Each statement is an FTS5 segment flush.
    assert!(buffered * 2 < eager, "buffered={buffered} eager={eager}");
}

#[test]
fn short_claim_batches_reuse_insert_and_rebind_graph_and_values() {
    let mut store = indexed_store();
    let at = "2026-12-01T00:00:00Z";
    let sql = format!("{}(?,?,?,?,?,?,?,?){}", super::HEAD, super::TAIL);
    store.conn.flush_prepared_statement_cache();
    let mut steps = 0;
    for name in ["alpha", "beta"] {
        let graph = store.intern(&format!("{NS}graph/{name}")).unwrap();
        let claim = datum(&store, "shared", LABEL, s(name), Op::Assert, at);
        store
            .transact_to_graph(std::slice::from_ref(&claim), at, None, Some(name), graph)
            .unwrap();
        let stmt = store.prepare_cached(&sql).unwrap();
        let total = stmt.get_status(rusqlite::StatementStatus::VmStep);
        assert!(total > steps, "insert was not reused");
        steps = total;
        let facts = store.entity_facts_in_graph(claim.entity, graph).unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].value, claim.value);
    }
}
