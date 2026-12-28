//! A `VALUES` list of exact subjects reads those subjects, never the graph.
//!
//! The bind join already evaluated the other operand once per listed value.
//! A listed IRI the store has never seen has no term id, though, and the leaf
//! took "no id" for "no binding": it read every fact in scope and dropped each
//! one. One unknown name in the list cost a full scan, and `LIMIT` could not
//! end it, because a scan that matches nothing never fills a limit.
//!
//! These tests count SQLite VM steps, so they measure work and not time. The
//! read model is off: it must not be what makes a lookup cheap.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{TemporalContext, query_temporal};
use crate::Store;

const G: &str = "http://example.org/g";
const TS: &str = "2026-01-01T00:00:00Z";
/// Facts per subject.
const WIDTH: i64 = 10;
/// VM steps one query over a short list may cost. A subject lookup takes a few
/// hundred; a scan takes at least ten for every fact in scope.
const LOOKUP_STEPS: u64 = 10_000;

/// `subjects` ten-fact subjects in ROOT, and as many others in graph [`G`].
fn store(subjects: i64) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_read_model_enabled(false);
    // Reserve the one SQLite progress callback for the step count.
    store.search_config_mut().query_timeout_ms = 0;
    let graph = store.graph_create(G).unwrap();
    let conn = &store.conn;
    // Load first and index after: the same indexes, built in one pass each.
    let indexes: Vec<(String, String)> = conn
        .prepare(
            "SELECT name, sql FROM sqlite_master
             WHERE type='index' AND tbl_name='facts' AND sql IS NOT NULL ORDER BY rowid",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!indexes.is_empty());
    for (name, _) in &indexes {
        conn.execute_batch(&format!("DROP INDEX {name}")).unwrap();
    }
    conn.execute(
        "INSERT INTO transactions(id, timestamp) VALUES (900000, ?1)",
        [TS],
    )
    .unwrap();
    for (from, name, count) in [
        (1_000, "p", WIDTH),
        (1_000_000, "root", subjects),
        (2_000_000, "named", subjects),
    ] {
        conn.execute(
            "WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i+1<?3)
             INSERT INTO terms(id, iri) SELECT ?1+i, 'http://example.org/' || ?2 || i FROM n",
            rusqlite::params![from, name, count],
        )
        .unwrap();
    }
    let value = crate::Value::Str("value".into()).to_bytes();
    for (from, g) in [(1_000_000, 0), (2_000_000, graph)] {
        conn.execute(
            "WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i+1<?2*?3)
             INSERT INTO facts(e, a, v, g, tx, valid_from, op)
             SELECT ?1 + i/?3, 1000 + i%?3, ?4, ?5, 900000, ?6, 1 FROM n",
            rusqlite::params![from, subjects, WIDTH, value, g, TS],
        )
        .unwrap();
    }
    for (_, sql) in &indexes {
        conn.execute_batch(sql).unwrap();
    }
    store
}

/// The rows of `sparql` as sorted text, and the SQLite VM steps they took.
fn run(store: &Store, sparql: &str, ctx: &TemporalContext) -> (Vec<String>, u64) {
    let ticks = Arc::new(AtomicU64::new(0));
    let seen = ticks.clone();
    let count = move || {
        seen.fetch_add(1, Ordering::Relaxed);
        false
    };
    store.conn.progress_handler(1, Some(count)).unwrap();
    let result = query_temporal(store, sparql, ctx);
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    let result = result.unwrap_or_else(|e| panic!("{sparql}: {e}"));
    let mut rows: Vec<String> = result
        .rows()
        .iter()
        .map(|row| {
            let mut cells: Vec<String> = row.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    (rows, ticks.load(Ordering::Relaxed))
}

/// Group patterns with the list at `@`, the kind of subject they reach, and
/// the rows each listed subject has.
fn shapes() -> Vec<(&'static str, String, usize)> {
    let p1 = "<http://example.org/p1>";
    let p2 = "<http://example.org/p2>";
    vec![
        ("root", "VALUES ?s { @ } ?s ?p ?o".into(), 10),
        ("root", "?s ?p ?o VALUES ?s { @ }".into(), 10),
        ("root", format!("VALUES ?s {{ @ }} ?s {p1} ?o"), 1),
        ("root", format!("VALUES ?s {{ @ }} ?s {p1} ?o ; ?p ?v"), 10),
        (
            "root",
            "VALUES ?s { @ } ?s ?p ?o FILTER(isLiteral(?o))".into(),
            10,
        ),
        (
            "root",
            format!("VALUES ?s {{ @ }} {{ ?s ?p ?o }} UNION {{ GRAPH <{G}> {{ ?s ?p ?o }} }}"),
            10,
        ),
        (
            "named",
            format!("VALUES ?s {{ @ }} GRAPH <{G}> {{ ?s ?p ?o }}"),
            10,
        ),
        (
            "named",
            format!("GRAPH <{G}> {{ VALUES ?s {{ @ }} ?s ?p ?o }}"),
            10,
        ),
        (
            "named",
            format!("GRAPH <{G}> {{ VALUES ?s {{ @ }} ?s {p1} ?o ; {p2} ?v }}"),
            1,
        ),
        ("named", "VALUES ?s { @ } GRAPH ?g { ?s ?p ?o }".into(), 10),
        (
            "named",
            "GRAPH ?g { ?s ?p ?o . VALUES ?s { @ } }".into(),
            10,
        ),
        // Either kind of graph at once, with the list before and after it.
        (
            "named",
            "VALUES ?s { @ } { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } }".into(),
            10,
        ),
        (
            "root",
            "{ { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } } VALUES ?s { @ }".into(),
            10,
        ),
        (
            "root",
            format!(
                "{{ {{ ?s ?p ?o }} UNION {{ GRAPH <{G}> {{ ?s ?p ?o }} }} }} VALUES ?s {{ @ }}"
            ),
            10,
        ),
        // The subjects come from another pattern, not from a list beside it.
        (
            "named",
            "{ SELECT ?s WHERE { VALUES ?s { @ } } } GRAPH ?g { ?s ?p ?o }".into(),
            10,
        ),
        (
            "named",
            "{ SELECT ?s WHERE { VALUES ?s { @ } } }
             { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } }"
                .into(),
            10,
        ),
    ]
}

/// Every shape over a list of known subjects, one with an unknown IRI or a
/// literal added (the same rows), and one of unknown IRIs only (no rows): each
/// for a few lookups.
#[test]
fn a_list_of_subjects_costs_lookups_on_a_million_facts() {
    let store = store(50_000);
    let facts: i64 = store
        .conn
        .query_row("SELECT count(*) FROM facts", [], |row| row.get(0))
        .unwrap();
    assert!(facts >= 1_000_000, "{facts}");
    let mut scans = Vec::new();
    for (kind, pattern, per_subject) in shapes() {
        let known = format!("<http://example.org/{kind}7> <http://example.org/{kind}4999>");
        let nobody = "<http://example.org/nobody>";
        for (list, values, matched) in [
            ("known", known.clone(), 2),
            ("one unknown", format!("{known} {nobody}"), 2),
            ("a literal", format!("{known} \"text\""), 2),
            (
                "all unknown",
                format!("{nobody} <http://example.org/noone>"),
                0,
            ),
        ] {
            let text = format!(
                "SELECT * WHERE {{ {} }} LIMIT 50",
                pattern.replace('@', &values)
            );
            let (rows, steps) = run(&store, &text, &TemporalContext::default());
            assert_eq!(rows.len(), matched * per_subject, "{text}");
            if steps > LOOKUP_STEPS {
                scans.push(format!("{steps} steps, {list}: {pattern}"));
            }
        }
    }
    // The step count can see a scan: this one is meant to be one.
    let (_, scan) = run(
        &store,
        "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }",
        &TemporalContext::default(),
    );
    assert!(scan > 1_000_000, "{scan}");
    assert!(scans.is_empty(), "whole-graph scans:\n{}", scans.join("\n"));
}

/// Dated reads take other access paths, so they are held to the same bound.
#[test]
fn a_list_of_subjects_costs_lookups_at_a_past_transaction_or_date() {
    let store = store(5_000);
    let mut scans = Vec::new();
    for (name, ctx) in [
        (
            "tx",
            TemporalContext {
                as_of_tx: Some(900_000),
                ..Default::default()
            },
        ),
        (
            "date",
            TemporalContext {
                valid_at: Some("2026-06-01T00:00:00Z".into()),
                ..Default::default()
            },
        ),
    ] {
        for (kind, pattern, per_subject) in shapes() {
            let list = format!("<http://example.org/{kind}7> <http://example.org/nobody>");
            let text = format!("SELECT * WHERE {{ {} }}", pattern.replace('@', &list));
            let (rows, steps) = run(&store, &text, &ctx);
            assert_eq!(rows.len(), per_subject, "{name}: {text}");
            if steps > LOOKUP_STEPS {
                scans.push(format!("{steps} steps, {name}: {pattern}"));
            }
        }
    }
    assert!(scans.is_empty(), "whole-graph scans:\n{}", scans.join("\n"));
}

/// OPTIONAL keeps the unknown value and probes only the known one.
#[test]
fn optional_over_a_list_keeps_unknown_values_without_a_scan() {
    let store = store(5_000);
    let (rows, steps) = run(
        &store,
        "SELECT * WHERE { VALUES ?s { <http://example.org/root7> <http://example.org/nobody> }
         OPTIONAL { ?s ?p ?o } }",
        &TemporalContext::default(),
    );
    assert_eq!(rows.len(), 11, "ten facts, and one row with only ?s");
    assert!(steps <= LOOKUP_STEPS, "{steps}");
    let (rows, steps) = run(
        &store,
        "SELECT * WHERE { VALUES ?s { <http://example.org/named7> <http://example.org/nobody> }
         OPTIONAL { GRAPH ?g { ?s ?p ?o } } }",
        &TemporalContext::default(),
    );
    assert_eq!(
        rows.len(),
        11,
        "ten facts in the graph, and one row with only ?s"
    );
    assert!(steps <= LOOKUP_STEPS, "{steps}");
}

/// A pattern whose subject an earlier pattern bound to a literal has no
/// solution: not the class's instances, and not a scan to find none.
#[test]
fn a_literal_reached_by_one_pattern_is_no_subject_of_the_next() {
    let mut store = store(1);
    crate::rdf::ingest_rdf(
        &mut store,
        br#"@prefix ex: <http://example.org/> .
            ex:a ex:knows "text" . ex:b ex:knows ex:c .
            ex:c a ex:C . ex:d a ex:C ."#
            .as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        TS,
        None,
        None,
    )
    .unwrap();
    let prefix = "PREFIX ex: <http://example.org/> SELECT ?x WHERE";
    for body in [
        "{ ?x ex:knows _:y . _:y a ex:C }",
        "{ ?x ex:knows ?y . ?y a ex:C }",
        "{ ?x ex:knows ?y . ?y ?q ?r }",
    ] {
        let (rows, _) = run(
            &store,
            &format!("{prefix} {body}"),
            &TemporalContext::default(),
        );
        let b = store.lookup("http://example.org/b").unwrap().unwrap();
        assert_eq!(rows, [format!("x=Ref({b})")], "{body}");
    }
}

#[test]
fn bound_graph_registry_is_not_scanned_per_row() {
    let store = store(64);
    let values = (0..64)
        .map(|i| format!("<http://example.org/named{i}>"))
        .collect::<Vec<_>>()
        .join(" ");
    let ctx = TemporalContext::default();
    let graph = "GRAPH ?g { ?s <http://example.org/p1> ?o }";
    let queries = [
        graph.to_string(),
        format!("{{ ?s ?p ?o }} UNION {{ {graph} }}"),
        format!("OPTIONAL {{ {graph} }}"),
    ]
    .map(|pattern| {
        format!("SELECT * FROM NAMED <{G}> WHERE {{ VALUES ?s {{ {values} }} {pattern} }}")
    });
    let before = queries.each_ref().map(|q| run(&store, q, &ctx));
    for i in 0..512 {
        let id = store
            .graph_create(&format!("http://example.org/hidden{i}"))
            .unwrap();
        if i == 0 {
            store
                .conn
                .execute(
                    "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
                 SELECT e,a,?2,?1,tx,valid_from,op FROM facts WHERE g <> 0",
                    rusqlite::params![id, crate::Value::Str("excluded".into()).to_bytes()],
                )
                .unwrap();
        }
    }
    let after = queries.each_ref().map(|q| run(&store, q, &ctx));
    let counts = std::array::from_fn::<_, 3, _>(|i| (before[i].1, after[i].1));
    for ((expected, _), (actual, _)) in before.into_iter().zip(after) {
        assert_eq!(expected.len(), 64);
        assert_eq!(actual, expected);
    }
    // Allow several registry passes for planning, but never one per row.
    assert!(
        counts.iter().all(|(small, large)| *large <= small + 50_000),
        "{counts:?}"
    );

    // Restricting the first seed must not consume the next seed's candidates.
    let seeded = format!(
        "SELECT * FROM NAMED <{G}> WHERE {{
            VALUES ?g {{ <http://example.org/hidden0> <{G}> }}
            GRAPH ?g {{ ?s <http://example.org/p1> ?o }}
        }}"
    );
    assert_eq!(
        run(&store, &seeded, &ctx).0,
        run(&store, &queries[0], &ctx).0
    );
    let both = seeded.replace("WHERE", "FROM NAMED <http://example.org/hidden0> WHERE");
    assert_eq!(run(&store, &both, &ctx).0.len(), 128);
}
