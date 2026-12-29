//! The batched type step gives the rows of one evaluation per row, in the same
//! order and under the same limits.
use std::fmt::Write as _;

use oxrdfio::RdfFormat;
use spargebra::Query;
use spargebra::algebra::GraphPattern;
use spargebra::term::TriplePattern;

use super::{BATCH, eval};
use crate::rdf::ingest_rdf;
use crate::sparql::triple::eval_triple_pattern;
use crate::sparql::{Bindings, GraphScope, TemporalContext, sparql_parser};
use crate::store::Store;
use crate::types::Value;

const NODES: usize = 2 * BATCH + 10;

/// Nodes that are in `ex:Top` directly, through a subclass, both, or not.
fn store() -> Store {
    let mut ttl = String::from(
        "@prefix ex: <http://example.org/> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
         ex:Mid rdfs:subClassOf ex:Top . ex:Leaf rdfs:subClassOf ex:Mid .\n",
    );
    for i in 0..NODES {
        let classes = ["ex:Top", "ex:Leaf", "ex:Top, ex:Mid", "ex:Other"][i % 4];
        writeln!(ttl, "ex:n{i} a {classes} .").unwrap();
    }
    from_turtle(&ttl)
}

fn from_turtle(ttl: &str) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    ingest_rdf(
        &mut store,
        ttl.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    store
}

fn pattern(text: &str) -> TriplePattern {
    let query = format!("PREFIX ex: <http://example.org/> SELECT * WHERE {{ {text} }}");
    let Query::Select { pattern, .. } = sparql_parser().parse_query(&query).unwrap() else {
        panic!("SELECT expected");
    };
    let GraphPattern::Project { inner, .. } = pattern else {
        panic!("projection expected");
    };
    let GraphPattern::Bgp { patterns } = *inner else {
        panic!("one group expected");
    };
    patterns[0].clone()
}

/// Rows that bind `?s` to every node twice, to a literal and to a query-only
/// term. `?n` numbers them.
fn rows(store: &Store) -> Vec<Bindings> {
    let mut subjects: Vec<Value> = (0..2 * NODES)
        .map(|i| format!("http://example.org/n{}", (i * 7) % NODES))
        .map(|iri| Value::Ref(store.lookup(&iri).unwrap().unwrap()))
        .collect();
    subjects.insert(3, Value::Str("n1".into()));
    subjects.insert(5, Value::Ref(-1));
    subjects
        .into_iter()
        .zip(0..)
        .map(|(subject, n)| {
            Bindings::from_iter([("s".to_string(), subject), ("n".to_string(), Value::Int(n))])
        })
        .collect()
}

fn one_by_one(
    store: &Store,
    tp: &TriplePattern,
    rows: &[Bindings],
    ctx: &TemporalContext,
) -> Vec<Bindings> {
    rows.iter()
        .flat_map(|row| eval_triple_pattern(store, tp, row, ctx).unwrap())
        .collect()
}

#[test]
fn more_subclasses_than_sqlite_variables() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.org/> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for i in 1..=32_767 {
        writeln!(ttl, "ex:c{i} rdfs:subClassOf ex:Top .").unwrap();
    }
    ttl.push_str("ex:last a ex:c32767 . ex:both a ex:Top, ex:c32767 . ex:other a ex:Other .");
    let store = from_turtle(&ttl);
    let rows: Vec<_> = ["last", "other", "both", "last"]
        .map(|name| {
            let id = store
                .lookup(&format!("http://example.org/{name}"))
                .unwrap()
                .unwrap();
            Bindings::from_iter([("s".to_string(), Value::Ref(id))])
        })
        .into();
    let tp = pattern("?s a ex:Top");
    let ctx = TemporalContext::default();
    let expected = one_by_one(&store, &tp, &rows, &ctx);
    assert_eq!(expected.len(), 3);
    assert_eq!(
        eval(&store, &tp, &rows, &ctx, None).unwrap().unwrap(),
        expected
    );
}

#[test]
fn a_batch_answers_like_one_evaluation_per_row() {
    let store = store();
    let rows = rows(&store);
    let contexts = [
        TemporalContext::default(),
        TemporalContext {
            as_of_tx: Some(i64::MAX),
            ..TemporalContext::default()
        },
        TemporalContext {
            valid_at: Some("2026-06-01T00:00:00Z".into()),
            ..TemporalContext::default()
        },
        TemporalContext {
            valid_at: Some("2025-06-01T00:00:00Z".into()),
            ..TemporalContext::default()
        },
    ];
    for ctx in &contexts {
        // The subject is bound, for all rows and for few.
        for class in ["ex:Top", "ex:Mid", "ex:Other", "ex:Absent"] {
            let tp = pattern(&format!("?s a {class}"));
            let expected = one_by_one(&store, &tp, &rows, ctx);
            let found = eval(&store, &tp, &rows, ctx, None).unwrap().unwrap();
            assert_eq!(found, expected, "{class} {ctx:?}");
        }
        // The subject is free or constant, so every row meets the same members.
        for text in ["?other a ex:Mid", "ex:n0 a ex:Top", "ex:n3 a ex:Top"] {
            let tp = pattern(text);
            let expected = one_by_one(&store, &tp, &rows[..4], ctx);
            let found = eval(&store, &tp, &rows[..4], ctx, None).unwrap().unwrap();
            assert_eq!(found, expected, "{text} {ctx:?}");
        }
    }
    let tp = pattern("?s a ex:Top");
    let members = one_by_one(&store, &tp, &rows, &contexts[0]).len();
    assert!(members > BATCH, "the result must need more than one batch");
}

#[test]
fn limits_stop_the_step_where_they_stopped_the_loop() {
    let store = store();
    let rows = rows(&store);
    let plain = TemporalContext::default();
    for text in ["?s a ex:Top", "?other a ex:Mid"] {
        let tp = pattern(text);
        let rows = &rows[..8];
        let all = one_by_one(&store, &tp, rows, &plain);
        for limit in [0, 1, 3, all.len(), all.len() + 1] {
            let found = eval(&store, &tp, rows, &plain, Some(limit)).unwrap();
            assert_eq!(found.unwrap(), all[..limit.min(all.len())], "{text}");
        }
        let capped = |cap| TemporalContext {
            materialization_cap: Some(cap),
            ..TemporalContext::default()
        };
        let fits = eval(&store, &tp, rows, &capped(all.len()), None).unwrap();
        assert_eq!(fits.unwrap(), all, "{text}");
        let limit = all.len() - 1;
        assert!(matches!(
            eval(&store, &tp, rows, &capped(limit), None),
            Err(crate::Error::QueryComplexity { limit: l }) if l == limit
        ));
    }
}

#[test]
fn only_an_expanded_type_is_batched() {
    let store = store();
    let rows = rows(&store);
    let plain = TemporalContext::default();
    let named = TemporalContext {
        graph: GraphScope::Named(vec![7]),
        ..TemporalContext::default()
    };
    for (text, ctx) in [
        ("?s a ex:Top", &named),
        ("?s a ?class", &plain),
        ("?s ex:p ex:Top", &plain),
    ] {
        let found = eval(&store, &pattern(text), &rows, ctx, None).unwrap();
        assert!(found.is_none(), "{text}");
    }
}
