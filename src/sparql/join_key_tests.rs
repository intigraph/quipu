//! A keyed join tries the same, small number of pairs in every process.
//!
//! Work is asserted through the execution profile's row counters, not a clock:
//! the defect was a plan that changed with the hash seed, so one fast run says
//! nothing. Each row map draws its own seed, so repeating a query in one
//! process samples the orders separate server processes would see.

use std::fmt::Write as _;

use oxrdfio::RdfFormat;
use serde_json::json;

use super::bind_join::SUBJECT_BIND_MAX_ROWS;
use super::pattern_util::{join_rows, merge_bindings};
use super::{Bindings, GraphScope, TemporalContext, query_temporal};
use crate::rdf::{ingest_rdf, ingest_rdf_to_graph};
use crate::store::Store;
use crate::types::Value;

const G: &str = "http://example.org/g";
const PREFIX: &str = "PREFIX ex: <http://example.org/> ";
/// Two inline types per activity, so this many activities pass the row limit
/// under which each row is probed instead of joined.
const ABOVE_BIND_LIMIT: usize = SUBJECT_BIND_MAX_ROWS / 2 + 100;

/// Rows the profiled operators read and produced while `work` ran, and the
/// pairs its keyed joins tried.
fn visits(work: impl FnOnce()) -> (u64, u64) {
    let profiled = super::profile::run(&json!({"execution_profile": true}), || {
        work();
        Ok(json!({}))
    })
    .unwrap();
    let mut total = 0;
    let mut pairs = 0;
    for path in profiled["execution_profile"]["paths"].as_array().unwrap() {
        let input = path["input_rows_sum"].as_u64().unwrap();
        total += input + path["output_rows_sum"].as_u64().unwrap();
        if path["path"] == "join_keyed_pairs" {
            pairs += input;
        }
    }
    (total, pairs)
}

fn add(store: &mut Store, turtle: &str, graph: Option<i64>, at: &str) -> i64 {
    let text = format!("@prefix ex: <http://example.org/> .\n{turtle}");
    let (bytes, format) = (text.as_bytes(), RdfFormat::Turtle);
    match graph {
        Some(g) => ingest_rdf_to_graph(store, bytes, format, None, at, None, None, g),
        None => ingest_rdf(store, bytes, format, None, at, None, None),
    }
    .unwrap()
    .0
}

fn refs(columns: &[(&str, Option<i64>)]) -> Bindings {
    columns
        .iter()
        .filter_map(|(name, id)| id.map(|id| ((*name).to_string(), Value::Ref(id))))
        .collect()
}

fn nested(left: &[Bindings], right: &[Bindings]) -> Vec<Bindings> {
    left.iter()
        .flat_map(|l| right.iter().filter_map(move |r| merge_bindings(l, r)))
        .collect()
}

#[test]
fn a_coarse_shared_column_never_decides_the_pairs() {
    // Rebuilt every time, so every round draws new hash seeds.
    for _ in 0..32 {
        let rows: Vec<_> = (0..200)
            .map(|i| refs(&[("e", Some(i)), ("type", Some(1000 + i % 2))]))
            .collect();
        let (_, pairs) = visits(|| {
            let joined = join_rows(&rows, &rows, &TemporalContext::default()).unwrap();
            assert_eq!(joined.len(), 200);
        });
        assert_eq!(pairs, 200);
    }
}

#[test]
fn columns_that_are_only_selective_together_are_used_together() {
    let rows: Vec<_> = (0..400)
        .map(|i| refs(&[("x", Some(i % 20)), ("y", Some(i / 20))]))
        .collect();
    let (_, pairs) = visits(|| {
        let joined = join_rows(&rows, &rows, &TemporalContext::default()).unwrap();
        assert_eq!(joined, nested(&rows, &rows));
    });
    assert_eq!(pairs, 400);
}

#[test]
fn a_partly_unbound_column_still_keys_when_it_offers_fewer_pairs() {
    // `?type` is bound everywhere and coarse; `?e` is selective, but a UNION
    // arm left it unbound on two right rows, which must meet every left row.
    let left: Vec<_> = (0..200)
        .map(|i| refs(&[("e", Some(i)), ("type", Some(1000 + i % 2))]))
        .collect();
    let right: Vec<_> = (0..200)
        .map(|i| {
            let e = (i % 100 != 50).then_some(i);
            refs(&[("e", e), ("type", Some(1000 + i % 2)), ("n", Some(i))])
        })
        .collect();
    let (_, pairs) = visits(|| {
        let joined = join_rows(&left, &right, &TemporalContext::default()).unwrap();
        // Same rows, in the order the nested loop gives them.
        assert_eq!(joined, nested(&left, &right));
    });
    assert_eq!(pairs, 198 + 2 * 200);
}

#[test]
fn choosing_a_key_stays_inside_the_deadline() {
    let rows: Vec<_> = (0..100).map(|i| refs(&[("e", Some(i))])).collect();
    let ctx = TemporalContext {
        deadline: Some(crate::time::Deadline::after_millis(0)),
        ..TemporalContext::default()
    };
    assert!(matches!(
        super::join_key::JoinKey::choose(&rows, &rows, &ctx),
        Err(crate::Error::QueryTimeout { .. })
    ));
}

#[test]
fn values_over_two_types_visits_rows_in_line_with_the_input() {
    for activities in [4_000usize, 13_000] {
        let mut store = Store::open_in_memory().unwrap();
        let g = store.graph_create(G).unwrap();
        let mut turtle = String::new();
        for i in 0..activities {
            let class = if i % 5 == 0 { "Run" } else { "Check" };
            writeln!(turtle, "ex:a{i} ex:about ex:e{i} . ex:e{i} a ex:{class} .").unwrap();
        }
        let tx = add(&mut store, &turtle, Some(g), "2026-12-01T00:00:00Z");
        let ctx = TemporalContext {
            as_of_tx: Some(tx),
            ..TemporalContext::default()
        };
        let sparql = format!(
            "{PREFIX} SELECT ?a ?type WHERE {{ GRAPH <{G}> {{
               ?a ex:about ?e . VALUES ?type {{ ex:Run ex:Check }} ?e a ?type }} }}"
        );
        for round in 0..8 {
            let (total, pairs) = visits(|| {
                let answer = query_temporal(&store, &sparql, &ctx).unwrap();
                assert_eq!(answer.rows().len(), activities);
            });
            // Below the limit each row is probed; above it the keyed join runs.
            let joined = 2 * activities > SUBJECT_BIND_MAX_ROWS;
            assert_eq!(pairs, if joined { activities as u64 } else { 0 });
            assert!(
                total <= 10 * activities as u64,
                "{activities} activities, round {round}: {total} rows visited"
            );
        }
    }
}

#[test]
fn every_way_to_ask_for_two_types_gives_the_same_solutions() {
    const ENTITIES: usize = 600;
    let mut store = Store::open_in_memory().unwrap();
    // The class hierarchy is ROOT's. A named graph reads types literally, so a
    // subclass instance answers for its own type only.
    add(
        &mut store,
        "ex:SubRun <http://www.w3.org/2000/01/rdf-schema#subClassOf> ex:Run .",
        None,
        "2026-12-01T00:00:00Z",
    );
    let g = store.graph_create(G).unwrap();
    let types = |e: usize| -> &'static [&'static str] {
        match e % 6 {
            0 => &["Run"],
            1 => &["Check"],
            2 => &["Run", "Check"],
            3 => &["SubRun"],
            4 => &["SubRun", "Check"],
            _ => &["Other"],
        }
    };
    let mut typed = String::new();
    for e in 0..ENTITIES {
        for class in types(e) {
            writeln!(typed, "ex:e{e} a ex:{class} .").unwrap();
        }
    }
    let mut turtle = typed.clone();
    for i in 0..ABOVE_BIND_LIMIT {
        writeln!(turtle, "ex:a{i} ex:about ex:e{} .", i % ENTITIES).unwrap();
    }
    add(&mut store, &turtle, Some(g), "2026-12-01T00:00:00Z");
    // The same types asserted again are still one solution each.
    let pin = add(&mut store, &typed, Some(g), "2026-12-02T00:00:00Z");
    // Only an unpinned read may see these.
    let late = "ex:late ex:about ex:e5 . ex:e5 a ex:Run .";
    add(&mut store, late, Some(g), "2026-12-03T00:00:00Z");

    let forms = [
        "VALUES ?type { ex:Run ex:Check } ?e a ?type .",
        "?e a ?type . VALUES ?type { ex:Run ex:Check }",
        "{ ?e a ex:Run . BIND(ex:Run AS ?type) } UNION { ?e a ex:Check . BIND(ex:Check AS ?type) }",
        "?e a ?type . FILTER(?type IN (ex:Run, ex:Check))",
    ];
    for pinned in [true, false] {
        let mut expected = Vec::new();
        let row = |e: usize, class: &str| {
            let id = |name: String| store.lookup(&format!("http://example.org/{name}")).unwrap();
            (id(format!("e{e}")).unwrap(), id(class.into()).unwrap())
        };
        for e in (0..ABOVE_BIND_LIMIT).map(|i| i % ENTITIES) {
            for class in types(e).iter().filter(|c| ["Run", "Check"].contains(c)) {
                expected.push(row(e, class));
            }
            if !pinned && e == 5 {
                expected.push(row(e, "Run"));
            }
        }
        if !pinned {
            expected.push(row(5, "Run"));
        }
        expected.sort_unstable();
        let ctx = TemporalContext {
            as_of_tx: pinned.then_some(pin),
            graph: GraphScope::Named(vec![g]),
            ..TemporalContext::default()
        };
        for form in forms {
            // `?a` is not projected, so every activity of an entity must leave
            // its own duplicate row.
            let sparql = format!(
                "{PREFIX} SELECT ?e ?type WHERE {{ GRAPH <{G}> {{ ?a ex:about ?e . {form} }} }}"
            );
            let answer = query_temporal(&store, &sparql, &ctx).unwrap();
            let mut actual: Vec<_> = answer
                .rows()
                .iter()
                .map(|row| match (row.get("e"), row.get("type")) {
                    (Some(Value::Ref(e)), Some(Value::Ref(class))) => (*e, *class),
                    other => panic!("unbound or literal answer: {other:?}"),
                })
                .collect();
            actual.sort_unstable();
            assert!(actual == expected, "pinned {pinned}: {form}");
        }
    }
}
