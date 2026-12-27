//! Seeding a `UNION` with a list of subjects answers what the join answers.
//!
//! `values_subject_tests` counts the work; these tests compare the rows, and
//! say for each shape whether it is seeded or keeps bottom-up evaluation.

use oxrdfio::RdfFormat;
use spargebra::algebra::GraphPattern;
use spargebra::{Query, SparqlParser};

use super::bind_join::{SUBJECT_BIND_MAX_ROWS, try_subject_bind_join, try_values_bind_join};
use super::pattern::eval_pattern_seeded;
use super::pattern_util::join_rows;
use super::{Bindings, TemporalContext, query};
use crate::rdf::{ingest_rdf, ingest_rdf_to_graph};
use crate::store::Store;

const TS: &str = "2026-10-07T00:00:00Z";
const PREFIX: &str = "PREFIX ex: <http://example.org/>";

/// ROOT and two named graphs. `ex:a ex:p 1` is in all three, so a branch that
/// lost or doubled a row changes a count.
fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let load = |store: &mut Store, graph: Option<&str>, body: &str| {
        let text = format!("@prefix ex: <http://example.org/> . {body}");
        match graph {
            None => ingest_rdf(
                store,
                text.as_bytes(),
                RdfFormat::Turtle,
                None,
                TS,
                None,
                None,
            ),
            Some(name) => {
                let g = store.graph_create(name).unwrap();
                ingest_rdf_to_graph(
                    store,
                    text.as_bytes(),
                    RdfFormat::Turtle,
                    None,
                    TS,
                    None,
                    None,
                    g,
                )
            }
        }
        .unwrap();
    };
    load(
        &mut store,
        None,
        "ex:a ex:p 1 ; ex:q ex:b . ex:b ex:p 2 . ex:c ex:p 3 . ex:g1 ex:p 7 .",
    );
    load(
        &mut store,
        Some("http://example.org/g1"),
        "ex:a ex:p 1 ; ex:q ex:c . ex:b ex:p 5 . ex:g1 ex:p 7 .",
    );
    load(
        &mut store,
        Some("http://example.org/g2"),
        "ex:a ex:p 1 . ex:c ex:p 6 ; ex:q ex:a .",
    );
    store
}

fn where_clause(body: &str) -> GraphPattern {
    let text = format!("{PREFIX} SELECT * WHERE {{ {body} }}");
    let Query::Select { mut pattern, .. } = SparqlParser::new().parse_query(&text).unwrap() else {
        panic!("not a SELECT");
    };
    while let GraphPattern::Project { inner, .. } = pattern {
        pattern = *inner;
    }
    pattern
}

/// Rows as sorted text: order is ignored, the number of duplicates is not.
fn bag(rows: &[Bindings]) -> Vec<String> {
    let mut rows: Vec<String> = rows
        .iter()
        .map(|row| {
            let mut cells: Vec<String> = row.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            cells.sort();
            cells.join(",")
        })
        .collect();
    rows.sort();
    rows
}

/// Compare the evaluator with a join of both operands evaluated alone. Returns
/// whether the right side was seeded, and the number of rows.
fn compare(store: &Store, body: &str, ctx: &TemporalContext) -> (bool, usize) {
    let pattern = where_clause(body);
    let GraphPattern::Join { left, right } = &pattern else {
        panic!("expected a Join: {pattern:?}");
    };
    let seed = Bindings::default();
    let (left_rows, left_vars) = eval_pattern_seeded(store, left, ctx, &seed).unwrap();
    let (right_rows, right_vars) = eval_pattern_seeded(store, right, ctx, &seed).unwrap();
    let joined = join_rows(&left_rows, &right_rows, ctx).unwrap();
    let (rows, header) = eval_pattern_seeded(store, &pattern, ctx, &seed).unwrap();
    assert_eq!(bag(&rows), bag(&joined), "{body}");
    let mut names = left_vars.clone();
    names.extend(right_vars.into_iter().filter(|v| !left_vars.contains(v)));
    assert_eq!(header, names, "{body}");
    let seeded = try_values_bind_join(store, left, right, ctx, &seed)
        .unwrap()
        .is_some()
        || try_subject_bind_join(store, right, ctx, &seed, &left_rows, &left_vars)
            .unwrap()
            .is_some();
    (seeded, rows.len())
}

const BOTH: &str = "{ ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } }";

#[test]
fn a_seeded_union_answers_what_the_join_answers() {
    let store = store();
    let sub = "SELECT ?s WHERE { VALUES ?s { ex:a ex:a ex:c } }";
    let edges = "{ ?s ex:p ?o BIND(ex:root AS ?from) }
                 UNION { GRAPH ?g { ?s ex:p ?o } BIND(ex:named AS ?from) }";
    for (body, rows) in [
        // a: 2 in ROOT, 2 in g1, 1 in g2. b: 1 and 1. c: 1 and 2 in g2.
        (format!("VALUES ?s {{ ex:a ex:b }} {BOTH}"), 7),
        (format!("{{ {BOTH} }} VALUES ?s {{ ex:a ex:b }}"), 7),
        // A value listed twice doubles its rows.
        (format!("VALUES ?s {{ ex:a ex:a ex:c }} {BOTH}"), 13),
        (format!("{{ {sub} }} {BOTH}"), 13),
        (format!("{{ {sub} }} GRAPH ?g {{ ?s ?p ?o }}"), 8),
        // The list binds ?g too: the ROOT branch ignores it, GRAPH obeys it.
        (
            format!("VALUES (?s ?g) {{ (ex:a ex:g1) (ex:a ex:g2) (ex:b UNDEF) }} {BOTH}"),
            9,
        ),
        // Names of no graph: an unknown IRI, a known node and a literal.
        (
            format!("VALUES (?s ?g) {{ (ex:a ex:nog) (ex:a ex:b) (ex:a \"g\") }} {BOTH}"),
            6,
        ),
        // ?s, ?g or both bound by a pattern, not a list.
        ("?s ex:q ?x . GRAPH ?g { ?s ex:p ?o }".into(), 2),
        ("{ ?g ex:p 7 } GRAPH ?g { ?s ex:p ?o }".into(), 3),
        ("VALUES ?s { ex:g1 } GRAPH ?s { ?s ?p ?o }".into(), 1),
        // One subject position for both, and a constant one in one branch.
        (
            format!("VALUES ?s {{ ex:a ex:c }} {{ ex:b ex:p ?o }} UNION {{ {BOTH} }}"),
            10,
        ),
        (format!("VALUES ?s {{ ex:a ex:b }} {edges}"), 5),
        (format!("{{ {edges} }} VALUES ?s {{ ex:a ex:b }}"), 5),
        // Nothing listed, nothing answered, the same columns.
        (format!("VALUES ?s {{ }} {BOTH}"), 0),
        (format!("{{ {BOTH} }} VALUES ?s {{ }}"), 0),
    ] {
        // `?g` alone names no subject to look up, so that shape is not seeded.
        let expected = !body.starts_with("{ ?g ex:p 7 }");
        assert_eq!(
            compare(&store, &body, &TemporalContext::default()),
            (expected, rows),
            "{body}"
        );
    }
}

#[test]
fn a_branch_that_is_no_subject_lookup_keeps_bottom_up_evaluation() {
    let store = store();
    let named = "GRAPH ?g { ?s ?p ?o }";
    for branch in [
        // The row does not narrow these: once per row would be a scan per row.
        "{ ?x ?y ?z }",
        "{ ?x ?y ?s }",
        "{ ?s ex:q ?x . ?x ?y ?z }",
        // These can see that ?s is bound before it is joined.
        "{ ?s ?p ?o FILTER(?o = 1) }",
        "{ ?x ex:p ?o FILTER(!BOUND(?s)) }",
        "{ ?s ex:p ?o OPTIONAL { ?s ex:q ?q } }",
        "{ ?s ?p ?o MINUS { ?s ex:q ?q } }",
        "{ ?s ex:q* ?o }",
        "{ SELECT ?s WHERE { ?s ex:p ?o } }",
        // One lookup for every pair of graphs.
        "{ GRAPH ?g { GRAPH ?h { ?s ?p ?o } } }",
    ] {
        for body in [
            format!("VALUES ?s {{ ex:a ex:c ex:nobody }} {branch} UNION {{ {named} }}"),
            format!("{{ {branch} UNION {{ {named} }} }} VALUES ?s {{ ex:a ex:c ex:nobody }}"),
            format!("{{ SELECT ?s {{ VALUES ?s {{ ex:a }} }} }} {branch} UNION {{ {named} }}"),
        ] {
            let (seeded, rows) = compare(&store, &body, &TemporalContext::default());
            assert!(!seeded, "{body}");
            assert!(rows > 0, "{body}");
        }
    }
    // A row that leaves ?s open asks for every subject.
    let open = format!("VALUES ?s {{ ex:a UNDEF }} {BOTH}");
    let (seeded, rows) = compare(&store, &open, &TemporalContext::default());
    assert!(!seeded);
    assert_eq!(rows, 5 + 12);
}

#[test]
fn the_dataset_and_the_date_bound_a_seeded_union() {
    let store = store();
    let list = "VALUES ?s { ex:a ex:c ex:nobody }";
    let count = |from: &str, body: &str| {
        let text = format!("{PREFIX} SELECT * {from} WHERE {{ {body} }}");
        query(&store, &text).unwrap().rows().len()
    };
    let g2 = "FROM NAMED <http://example.org/g2>";
    for body in [
        format!("{list} {BOTH}"),
        format!("{{ {BOTH} }} {list}"),
        format!("{{ SELECT ?s WHERE {{ {list} }} }} {BOTH}"),
    ] {
        assert_eq!(count("", &body), 3 + 5, "{body}");
        // FROM NAMED alone leaves the default graph empty.
        assert_eq!(count(g2, &body), 3, "{body}");
        let both = format!("FROM <http://example.org/g1> {g2}");
        assert_eq!(count(&both, &body), 2 + 3, "{body}");
        assert_eq!(count("FROM NAMED <http://example.org/nog>", &body), 0);
        let tx = store.latest_tx_id().unwrap();
        for (ctx, rows) in [
            (
                TemporalContext {
                    as_of_tx: Some(tx),
                    ..Default::default()
                },
                8,
            ),
            (
                TemporalContext {
                    valid_at: Some("2027-01-01T00:00:00Z".into()),
                    ..Default::default()
                },
                8,
            ),
            (
                TemporalContext {
                    valid_at: Some("2025-01-01T00:00:00Z".into()),
                    ..Default::default()
                },
                0,
            ),
        ] {
            assert_eq!(compare(&store, &body, &ctx), (true, rows), "{body}");
        }
    }
}

/// `GRAPH ?g` is one lookup per named graph for every row, so the bound counts
/// both: two graphs halve the rows that are looked up.
#[test]
fn the_bound_on_lookups_counts_the_named_graphs() {
    let store = store();
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    let a = store.lookup("http://example.org/a").unwrap().unwrap();
    let row = Bindings::from_iter([("s".into(), crate::Value::Ref(a))]);
    let vars = ["s".to_string()];
    let right = where_clause("GRAPH ?g { ?s ex:nothing ?o }");
    let half = SUBJECT_BIND_MAX_ROWS / 2;
    for (rows, seeded) in [(half, true), (half + 1, false)] {
        let rows = vec![row.clone(); rows];
        let bound = try_subject_bind_join(&store, &right, &ctx, &seed, &rows, &vars).unwrap();
        assert_eq!(bound.is_some(), seeded, "{}", rows.len());
    }
}
