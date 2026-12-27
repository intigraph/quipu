//! The unanchored all-graph subject scan, its equivalent spellings, and every
//! neighbouring query that must keep its answer.
use std::cell::Cell;

use super::enforced;
use crate::sparql::{TemporalContext, query, query_temporal};
use crate::store::Datum;
use crate::types::{Op, Value};
use crate::{Error, Store};

const TS: &str = "2026-01-01T00:00:00Z";
const GRAPHS: usize = 4;
const PER_GRAPH: usize = 25;
/// Current named-graph facts in [`fixture`].
const FACTS: usize = GRAPHS * PER_GRAPH;

fn fact(store: &Store, subject: &str, value: &str) -> Datum {
    Datum {
        entity: store.intern(subject).unwrap(),
        attribute: store.intern("urn:p:note").unwrap(),
        value: Value::Str(value.into()),
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    }
}

/// Four graphs of 25 facts; exactly one subject contains "rare".
fn fixture(budget: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for g in 0..GRAPHS {
        let graph = store.graph_create(&format!("urn:graph:{g}")).unwrap();
        let datums: Vec<_> = (0..PER_GRAPH)
            .map(|i| {
                let name = if (g, i) == (2, 7) { "rare" } else { "common" };
                fact(&store, &format!("urn:{name}:{g}:{i}"), "text")
            })
            .collect();
        store
            .transact_to_graph(&datums, TS, None, None, graph)
            .unwrap();
    }
    store.search_config_mut().max_join_rows = budget;
    store
}

fn count(store: &Store, text: &str) -> crate::Result<usize> {
    enforced(true, || query(store, text)).map(|result| result.rows().len())
}

fn refused(store: &Store, text: &str) -> bool {
    match enforced(true, || query(store, text)) {
        Err(Error::UnanchoredScan { limit }) => {
            assert_eq!(limit, store.search_config().max_join_rows, "{text}");
            true
        }
        Err(other) => panic!("{text}: {other}"),
        Ok(_) => false,
    }
}

#[test]
fn sparse_and_zero_match_scans_refuse_only_past_the_budget() {
    for (needle, matches) in [("rare", 1), ("absent", 0)] {
        for limit in ["", "LIMIT 20", "LIMIT 1", "LIMIT 20 OFFSET 5"] {
            let text = format!(
                "SELECT ?g ?s ?p ?o WHERE {{ GRAPH ?g {{ ?s ?p ?o }} \
                 FILTER(CONTAINS(STR(?s), \"{needle}\")) }} {limit}"
            );
            let answer = if limit.contains("OFFSET") { 0 } else { matches };
            // Before: the evaluator accepts it at any size, LIMIT or not.
            let past = fixture(FACTS - 1);
            assert_eq!(query(&past, &text).unwrap().rows().len(), answer);
            assert!(refused(&past, &text), "{text}");
            // At the budget the complete answer is unchanged.
            assert_eq!(count(&fixture(FACTS), &text).unwrap(), answer, "{text}");
            // 0 disables the budget, as it does for joins.
            assert_eq!(count(&fixture(0), &text).unwrap(), answer, "{text}");
        }
    }
}

#[test]
fn refusal_names_the_cause_the_limit_and_a_way_forward() {
    let store = fixture(10);
    let error = enforced(true, || {
        query(
            &store,
            "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\")) } LIMIT 20",
        )
    })
    .unwrap_err()
    .to_string();
    for part in [
        "refused before execution",
        "more than 10 ([quipu.search] max_join_rows)",
        "LIMIT caps matches",
        "not an empty answer",
        "GRAPH <iri>",
        "FROM NAMED <iri>",
        "quipu_search",
    ] {
        assert!(error.contains(part), "{part}: {error}");
    }
}

#[test]
fn equivalent_spellings_are_refused_alike() {
    let store = fixture(10);
    for body in [
        "GRAPH ?x { ?a ?b ?c } FILTER(CONTAINS(STR(?a), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), \"rare\")) }",
        "GRAPH ?g { ?s ?p [] } FILTER(CONTAINS(STR(?s), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(LCASE(STR(?s)), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(REGEX(STR(?s), \"rare\", \"i\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(STRSTARTS(STR(?s), \"urn:rare\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(STRENDS(STR(?s), \":7\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(STRAFTER(STR(?s), \"rare\") != \"\")",
        "GRAPH ?g { ?s ?p ?o } FILTER(STR(?s) = \"urn:rare:2:7\")",
        "GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\") || CONTAINS(STR(?s), \"x\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(!CONTAINS(STR(?s), \"common\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(isIRI(?s) && CONTAINS(STR(?s), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o } FILTER(isLiteral(?o)) FILTER(CONTAINS(STR(?s), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o } BIND(STR(?s) AS ?t) FILTER(CONTAINS(?t, \"rare\"))",
        "GRAPH ?g { ?s ?p ?o BIND(?s AS ?t) BIND(STR(?t) AS ?u) } FILTER(?u = \"urn:rare:2:7\")",
        "GRAPH ?g { ?s ?p ?o } BIND(CONTAINS(STR(?s), \"rare\") AS ?hit) FILTER(?hit)",
        "GRAPH ?g { ?s ?p ?o . ?s ?q ?r } FILTER(CONTAINS(STR(?s), \"rare\"))",
        "{ GRAPH ?g { ?s ?p ?o } } UNION { GRAPH <urn:graph:0> { ?s ?p ?o } } \
         FILTER(CONTAINS(STR(?s), \"rare\"))",
        "GRAPH ?g { ?s ?p ?o } OPTIONAL { ?s <urn:p:label> ?l } FILTER(CONTAINS(STR(?s), \"rare\"))",
        "{ SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o } } } FILTER(CONTAINS(STR(?s), \"rare\"))",
    ] {
        for text in [
            format!("SELECT * WHERE {{ {body} }} LIMIT 20"),
            format!("SELECT DISTINCT ?s WHERE {{ {body} }} ORDER BY ?s LIMIT 20"),
            format!("SELECT (COUNT(*) AS ?n) WHERE {{ {body} }}"),
            format!("ASK {{ {body} }}"),
        ] {
            assert!(refused(&store, &text), "{text}");
        }
    }
    assert!(refused(
        &store,
        "CONSTRUCT { ?s ?p ?o } WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\")) }"
    ));
}

/// Every control runs on a store past its budget, so only the query's shape can
/// be what permits it, and it answers exactly as it does without the check.
#[test]
fn anchored_scoped_and_ordinary_queries_keep_their_answers() {
    let test = "FILTER(CONTAINS(STR(?s), \"rare\"))";
    let mut answered = 0;
    for text in [
        // Anchored on a predicate, object, type or subject.
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s <urn:p:note> ?o }} {test} }} LIMIT 20"),
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p \"text\" }} {test} }} LIMIT 20"),
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s <urn:p:note> ?n . ?s ?p ?o }} {test} }}"),
        "SELECT ?o WHERE { GRAPH ?g { <urn:rare:2:7> ?p ?o } }".into(),
        "SELECT ?o WHERE { GRAPH ?g { ?s ?p ?o } FILTER(?s = <urn:rare:2:7>) }".into(),
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} FILTER(?p = <urn:p:note>) {test} }}"),
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o {test} }} FILTER(?p IN (<urn:p:note>)) }}"),
        // Scoped to named graphs.
        format!("SELECT ?s WHERE {{ GRAPH <urn:graph:2> {{ ?s ?p ?o }} {test} }} LIMIT 20"),
        format!("SELECT ?s FROM <urn:graph:2> WHERE {{ ?s ?p ?o {test} }} LIMIT 20"),
        format!(
            "SELECT ?s FROM NAMED <urn:graph:2> WHERE {{ GRAPH ?g {{ ?s ?p ?o }} {test} }} LIMIT 20"
        ),
        format!(
            "SELECT ?s WHERE {{ VALUES ?g {{ <urn:graph:2> }} GRAPH ?g {{ ?s ?p ?o }} {test} }}"
        ),
        format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} FILTER(?g = <urn:graph:2>) {test} }}"),
        // The default graph, and scans with no subject computation.
        format!("SELECT ?s WHERE {{ ?s ?p ?o {test} }} LIMIT 20"),
        "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } } LIMIT 20".into(),
        "SELECT DISTINCT ?g WHERE { GRAPH ?g { ?s ?p ?o } }".into(),
        "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } FILTER(STRENDS(STR(?g), \":2\")) } LIMIT 20".into(),
        "SELECT ?o WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?o), \"text\")) } LIMIT 20"
            .into(),
        // A bounded subselect, and text that only looks like the shape.
        format!("SELECT ?s WHERE {{ {{ SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} LIMIT 5 }} {test} }}"),
        "SELECT ?q WHERE { VALUES ?q { \"GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), 'rare'))\" } }"
            .into(),
    ] {
        let mut store = fixture(0);
        let expected = query(&store, &text).unwrap().rows().len();
        store.search_config_mut().max_join_rows = FACTS - 1;
        assert_eq!(count(&store, &text).unwrap(), expected, "{text}");
        answered += expected;
    }
    assert!(answered > 0, "the controls must read something");
}

#[test]
fn enforcement_is_opt_in_and_restored_after_errors_and_panics() {
    let store = fixture(10);
    let text = "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\")) }";
    assert!(refused(&store, text));
    assert_eq!(query(&store, text).unwrap().rows().len(), 1);
    let unwound = std::panic::catch_unwind(|| enforced(true, || panic!("stop")));
    assert!(unwound.is_err());
    assert_eq!(query(&store, text).unwrap().rows().len(), 1);
    enforced(true, || {
        assert_eq!(
            enforced(false, || query(&store, text))
                .unwrap()
                .rows()
                .len(),
            1
        );
        assert!(query(&store, text).is_err());
    });
}

#[test]
fn an_expired_deadline_is_still_a_timeout() {
    let store = fixture(FACTS);
    let ctx = TemporalContext {
        deadline: Some(crate::time::Deadline::after_millis(0)),
        ..TemporalContext::default()
    };
    let text = "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\")) }";
    let error = enforced(true, || query_temporal(&store, text, &ctx)).unwrap_err();
    assert!(matches!(error, Error::QueryTimeout { .. }), "{error}");
}

#[test]
fn a_store_without_the_membership_index_decides_alike() {
    let text = "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), \"rare\")) }";
    for (budget, refuses) in [(FACTS, false), (FACTS - 1, true)] {
        let store = fixture(budget);
        store
            .conn
            .execute_batch("DROP INDEX idx_current_g")
            .unwrap();
        assert_eq!(refused(&store, text), refuses);
    }
}

thread_local! {
    static VISITS: Cell<Option<usize>> = const { Cell::new(None) };
}

#[test]
fn shared_bind_chain_has_linear_visits_and_observes_deadlines() {
    let store = Store::open_in_memory().unwrap();
    let mut text = String::from("SELECT * WHERE { GRAPH ?g { ?s ?p ?a0 } ");
    for i in 0..40 {
        text.push_str(&format!("BIND(?a{i} + ?a{i} AS ?a{}) ", i + 1));
    }
    text.push_str("FILTER(STR(?a40) = 'x') }");
    let parsed = crate::sparql::sparql_parser().parse_query(&text).unwrap();
    let mut ctx = TemporalContext {
        row_cap: Some(1),
        ..Default::default()
    };
    VISITS.set(Some(0));
    enforced(true, || super::check(&store, &parsed, &ctx)).unwrap();
    assert_eq!(VISITS.take(), Some(40 * 3 + 4));
    ctx.deadline = Some(crate::time::Deadline::after_millis(0));
    assert!(matches!(
        enforced(true, || super::check(&store, &parsed, &ctx)),
        Err(Error::QueryTimeout { .. })
    ));
}

#[test]
fn ordered_source_needs_a_limit_and_text_refusal_takes_precedence() {
    let mut store = fixture(FACTS - 1);
    let ordered = |limit: &str| {
        format!(
            "SELECT ?s WHERE {{ {{ SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} ORDER BY ?s {limit} }} FILTER(CONTAINS(STR(?s), 'rare')) }}"
        )
    };
    assert!(!refused(&store, &ordered("LIMIT 5")));
    let text = ordered("");
    assert!(refused(&store, &text));
    store.search_config_mut().refuse_unbound_text_scans = true;
    let input = serde_json::json!({"query": text});
    let err = enforced(true, || crate::mcp::query_result(&store, &input)).unwrap_err();
    assert!(
        matches!(err, Error::InvalidValue(ref msg) if msg.contains("refuse_unbound_text_scans") && msg.matches("refused").count() == 1),
        "{err}"
    );
}

pub(super) fn visit() {
    if let Some(count) = VISITS.get() {
        assert!(count < 128, "repeated expression expansion");
        VISITS.set(Some(count + 1));
    }
}

#[test]
fn hidden_subject_name_can_be_reused_for_a_predicate() {
    let store = fixture(FACTS - 1);
    let text = "SELECT ?p WHERE { { SELECT ?p WHERE { GRAPH ?g { ?s ?p ?o } } } \
                BIND(?p AS ?s) FILTER(STR(?s) = 'urn:p:note') } LIMIT 1";
    let expected = query(&store, text).unwrap();
    assert_eq!(expected.rows().len(), 1);
    let actual = enforced(true, || query(&store, text)).unwrap();
    assert_eq!(actual.rows(), expected.rows());
}

#[test]
fn outer_graph_pin_does_not_anchor_a_hidden_graph() {
    let store = fixture(FACTS - 1);
    let scan = |projection: &str, name: &str, binding: &str| {
        let text = format!(
            "SELECT {name} WHERE {{ {{ SELECT {projection} WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} }} \
             {binding} FILTER(?g = <urn:graph:0> && STR({name}) = 'rare') }}"
        );
        refused(&store, &text)
    };
    assert!(!scan("?g ?s", "?s", ""));
    let reuse = "BIND(<urn:graph:0> AS ?g)";
    assert_eq!(
        [
            scan("?s", "?s", reuse),
            scan("(?s AS ?alias)", "?alias", reuse)
        ],
        [true, true]
    );
}

#[test]
fn offset_alone_does_not_bound_an_ordered_source() {
    let store = fixture(FACTS - 1);
    let ordered = |slice: &str| {
        format!(
            "SELECT ?s WHERE {{ {{ SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} ORDER BY ?s {slice} }} FILTER(CONTAINS(STR(?s), 'rare')) }}"
        )
    };
    assert!(!refused(&store, &ordered("LIMIT 5 OFFSET 1")));
    assert!(refused(&store, &ordered("OFFSET 1")));
}
