//! ASK over named graphs: the scan stops early, and the answer never changes.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use oxrdfio::RdfFormat;
use spargebra::algebra::GraphPattern;

use super::exists_row_limit;
use crate::sparql::{TemporalContext, eval_parsed, graph_filter, sparql_parser};
use crate::{Store, rdf::ingest_rdf_to_graph};

const AT: &str = "2026-01-01T00:00:00Z";
const BIG: usize = 3000;

fn load(store: &mut Store, graph: &str, turtle: &str) {
    let gid = store
        .overlay_create(&format!("http://example.org/{graph}"), 0)
        .unwrap();
    ingest_rdf_to_graph(
        store,
        turtle.as_bytes(),
        RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        gid,
    )
    .unwrap();
}

/// `big` holds [`BIG`] facts, `small` and `twin` hold one identical fact,
/// `empty` is registered without facts, and `absent` is never registered.
fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let many: String = (0..BIG)
        .map(|i| {
            format!(
                "<http://example.org/s{i}> <http://example.org/p> {i} ; a <http://example.org/C> .\n"
            )
        })
        .collect();
    load(&mut store, "empty", "");
    load(&mut store, "big", &many);
    for graph in ["small", "twin"] {
        load(
            &mut store,
            graph,
            "<http://example.org/only> <http://example.org/q> 1 .",
        );
    }
    store
}

fn ask_pattern(text: &str) -> GraphPattern {
    let query = sparql_parser().parse_query(text).unwrap();
    let spargebra::Query::Ask { pattern, .. } = query else {
        panic!("expected an ASK query: {text}");
    };
    pattern
}

fn cap(body: &str) -> Option<usize> {
    let text = format!("PREFIX e: <http://example.org/> ASK {{ {body} }}");
    exists_row_limit(&ask_pattern(&text), &TemporalContext::default())
}

/// The answer, and the SQLite VM instructions spent on it. `eval_parsed` is
/// called directly: the public entry installs its own progress handler.
fn ask(store: &Store, text: &str) -> (bool, usize) {
    let text = format!("PREFIX e: <http://example.org/> {text}");
    let parsed = sparql_parser().parse_query(&text).unwrap();
    let ticks = Arc::new(AtomicUsize::new(0));
    let seen = ticks.clone();
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                seen.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let result = eval_parsed(store, parsed, &TemporalContext::default());
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    let crate::sparql::QueryResult::Ask(answer) = result.unwrap() else {
        panic!("expected an ASK result: {text}");
    };
    (answer, ticks.load(Ordering::Relaxed))
}

#[test]
fn the_one_row_cap_passes_through_graph_only_where_the_first_row_decides() {
    for body in [
        "GRAPH e:g { ?s ?p ?o }",
        "?s e:p ?o . ?s e:q ?v",
        "GRAPH e:g { SELECT ?s { ?s ?p ?o } }",
        "GRAPH e:g { GRAPH e:h { ?s ?p ?o } }",
        "GRAPH ?g { ?s ?p ?o }",
        "GRAPH ?g { ?g ?p ?o }",
    ] {
        assert_eq!(cap(body), Some(1), "{body}");
    }
    for body in [
        // Correct under a cap, but the star planners need the full scan.
        "GRAPH e:g { ?s e:p ?o . ?s e:q ?v }",
        "GRAPH e:g { ?s ?p ?o FILTER(?o = 1) }",
        "GRAPH e:g { ?s ?p ?o MINUS { ?s e:q ?o } }",
        "GRAPH e:g { ?s ?p ?o } FILTER(?o = 1)",
        "GRAPH ?g { ?s ?p ?o } FILTER(?g = e:g)",
        "GRAPH ?g { ?s ?p ?o FILTER(?o = 1) }",
        "GRAPH e:g { ?s ?p ?o } GRAPH e:h { ?s ?p ?o }",
        "GRAPH e:g { ?s e:p+ ?o }",
    ] {
        assert_eq!(cap(body), None, "{body}");
    }
}

#[test]
fn a_named_graph_ask_does_not_scan_the_graph() {
    let store = fixture();
    // Control: the instrument sees a scan that has to read every fact.
    let (answer, full) = ask(&store, "ASK { GRAPH e:big { ?s ?p ?o FILTER(?o = -1) } }");
    assert!(!answer);
    assert!(
        full > BIG,
        "the instrument must observe a full scan: {full}"
    );
    for text in [
        "ASK { GRAPH e:big { ?s ?p ?o } }",
        "ASK { GRAPH e:big { ?s e:p ?o } }",
        "ASK { GRAPH e:big { ?s a e:C } }",
        "ASK { GRAPH e:big { SELECT ?s { ?s ?p ?o } } }",
        "ASK { GRAPH ?g { ?s ?p ?o } }",
    ] {
        let (answer, steps) = ask(&store, text);
        eprintln!("ASK_VM_STEPS full={full} steps={steps} {text}");
        assert!(answer, "{text}");
        assert!(steps > 0, "the instrument must observe SQLite work: {text}");
        assert!(
            steps < 1000,
            "{text} took {steps} VM steps, a full scan {full}"
        );
    }
}

#[test]
fn a_graph_variable_ask_stops_at_the_first_graph_with_a_solution() {
    let store = fixture();
    let scans = |text: &str| {
        graph_filter::scans(true);
        let answer = ask(&store, text).0;
        (answer, graph_filter::scans(true))
    };
    // `empty` is registered first and has no solution, so `big` is also read.
    assert_eq!(scans("ASK { GRAPH ?g { ?s ?p ?o } }"), (true, 2));
    let (answer, all) = scans("ASK { GRAPH ?g { ?s e:missing ?o } }");
    assert!(!answer);
    assert!(all >= 4, "a negative answer must read every graph: {all}");
}

#[test]
fn named_graph_answers_match_full_evaluation() {
    let store = fixture();
    let ctx = TemporalContext::default();
    for (text, want) in [
        // Populated, empty and absent graphs.
        ("ASK { GRAPH e:big { ?s ?p ?o } }", true),
        ("ASK { GRAPH e:empty { ?s ?p ?o } }", false),
        ("ASK { GRAPH e:absent { ?s ?p ?o } }", false),
        // Isolation: the fact exists, but in another graph.
        ("ASK { ?s ?p ?o }", false),
        ("ASK { ?s e:q ?o }", false),
        ("ASK { GRAPH e:small { ?s e:q ?o } }", true),
        ("ASK { GRAPH e:big { ?s e:q ?o } }", false),
        ("ASK { GRAPH e:small { ?s e:p ?o } }", false),
        ("ASK FROM NAMED e:small { GRAPH e:big { ?s ?p ?o } }", false),
        ("ASK FROM NAMED e:big { GRAPH e:big { ?s ?p ?o } }", true),
        // Only the last fact read satisfies these.
        ("ASK { GRAPH e:big { ?s ?p 2999 } }", true),
        ("ASK { GRAPH e:big { ?s ?p ?o FILTER(?o = 2999) } }", true),
        ("ASK { GRAPH e:big { ?s ?p ?o } FILTER(?o = 2999) }", true),
        ("ASK { GRAPH e:big { ?s ?p ?o FILTER(?o = -1) } }", false),
        // MINUS removes some of the rows, then all of them.
        ("ASK { GRAPH e:big { ?s ?p ?o MINUS { ?s e:p ?o } } }", true),
        ("ASK { GRAPH e:big { ?s ?p ?o MINUS { ?s ?p ?o } } }", false),
        // Joins, repeated variables and nested scopes.
        ("ASK { GRAPH e:big { ?s e:p 2999 . ?s a ?c } }", true),
        ("ASK { GRAPH e:big { ?s e:p ?o . ?s e:q ?v } }", false),
        ("ASK { GRAPH e:big { ?s ?p ?s } }", false),
        ("ASK { GRAPH e:absent { GRAPH e:big { ?s ?p ?o } } }", true),
        ("ASK { GRAPH e:big { GRAPH e:absent { ?s ?p ?o } } }", false),
        // GRAPH ?g, including a fact held by two graphs.
        ("ASK { GRAPH ?g { e:only e:q 1 } }", true),
        ("ASK { GRAPH ?g { ?s e:missing ?o } }", false),
        ("ASK { GRAPH ?g { ?g ?p ?o } }", false),
        ("ASK { GRAPH ?g { ?s ?p ?o } FILTER(?g = e:twin) }", true),
        ("ASK { GRAPH ?g { ?s ?p ?o } FILTER(?g = e:empty) }", false),
        ("ASK FROM NAMED e:twin { GRAPH ?g { ?s e:q ?o } }", true),
        ("ASK FROM NAMED e:empty { GRAPH ?g { ?s ?p ?o } }", false),
    ] {
        assert_eq!(ask(&store, text).0, want, "{text}");
        if !text.contains("FROM NAMED") {
            let pattern = ask_pattern(&format!("PREFIX e: <http://example.org/> {text}"));
            let (rows, _) = crate::sparql::pattern::eval_pattern(&store, &pattern, &ctx).unwrap();
            assert_eq!(!rows.is_empty(), want, "uncapped {text}");
        }
    }
}

#[test]
fn graph_variable_ask_keeps_duplicate_bindings_and_self_describing_graphs() {
    let mut store = fixture();
    // One fact held by two graphs is two solutions, one for each `?g`.
    let text = "SELECT ?g { GRAPH ?g { <http://example.org/only> ?p ?o } }";
    let both = crate::sparql::query(&store, text).unwrap();
    assert_eq!(both.rows().len(), 2);
    assert_ne!(both.rows()[0]["g"], both.rows()[1]["g"]);
    assert!(ask(&store, "ASK { GRAPH ?g { e:only ?p ?o } }").0);

    // The first fact of `about` does not name its graph. The cap counts rows
    // that agree with `?g`, so the later one that does must still be found.
    load(
        &mut store,
        "about",
        "@prefix e: <http://example.org/> . e:x e:r e:y . e:z e:r e:about .",
    );
    assert!(ask(&store, "ASK { GRAPH ?g { ?s e:r ?g } }").0);
    assert!(!ask(&store, "ASK { GRAPH ?g { ?g e:r ?o } }").0);
}

#[test]
fn a_named_text_match_ask_keeps_its_answer() {
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().keyword = true;
    store.search_config_mut().named_graphs = true;
    store.initialize_lexical_index().unwrap();
    load(&mut store, "empty", "");
    load(
        &mut store,
        "g",
        "@prefix r: <http://www.w3.org/2000/01/rdf-schema#> .
         <urn:a> r:label \"pear\" . <urn:b> r:label \"orchard\" .",
    );
    for (scope, word, want) in [
        ("e:g", "orchard", true),
        ("e:g", "zebra", false),
        ("e:empty", "orchard", false),
        ("?g", "orchard", true),
        ("?g", "zebra", false),
    ] {
        let text = format!("ASK {{ GRAPH {scope} {{ ?s <urn:quipu:textMatch> \"{word}\" }} }}");
        assert_eq!(ask(&store, &text).0, want, "{text}");
    }
}
