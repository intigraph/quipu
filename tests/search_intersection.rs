//! Offline cost probe. Run with --nocapture to compare stages on the same store.
use oxrdfio::RdfFormat;
use quipu::{Store, rdf::ingest_rdf_to_graph, sparql::query};
use std::time::Instant;

const GRAPHS: [&str; 2] = ["urn:project", "urn:ephemeral"];
const TERMS: [&str; 3] = ["edited", "lab", "control"];

fn fixture(size: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for (i, graph) in GRAPHS.iter().enumerate() {
        let id = store.graph_create(graph).unwrap();
        let mut data = String::new();
        for n in 0..size {
            let title = match n {
                0 => "Edited lab control",
                1 => "Lab",
                _ => "Collaborative control",
            };
            let key = if n == 0 { 0 } else { 2 * n + i };
            data.push_str(&format!("<urn:item:{i}:{n}> a <urn:Action> ; <urn:id> \"{key}\" ; <urn:name> \"{title}\" ; <urn:label> \"Edited lab control\" ; <urn:description> \"control\" .\n"));
        }
        ingest_rdf_to_graph(
            &mut store,
            data.as_bytes(),
            RdfFormat::Turtle,
            None,
            "2026-10-01T00:00:00Z",
            None,
            None,
            id,
        )
        .unwrap();
    }
    while !store.backfill_substring_batch(10000).unwrap().complete {}
    assert!(store.substring_index_ready().unwrap());
    store
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Text,
    Identity,
    Effective,
}

fn term(word: &str, stage: Stage) -> String {
    let graphs = GRAPHS.map(|graph| {
        let branches = ["name","label","description"].map(|predicate| {
            let fallback = if predicate == "label" {
                "FILTER NOT EXISTS { ?s <urn:name> ?name FILTER(isLiteral(?name) && sameTerm(?name, STR(?name))) }"
            } else { "" };
            let shadow = if graph == GRAPHS[0] && matches!(stage, Stage::Effective) {
                "FILTER NOT EXISTS { GRAPH <urn:ephemeral> { ?shadow a <urn:Action> ; <urn:id> ?id } }"
            } else { "" };
            let guard = if matches!(stage, Stage::Text) { String::new() } else {
                format!("FILTER EXISTS {{ ?s <urn:id> ?id . FILTER(isLiteral(?id) && sameTerm(?id, STR(?id))) ?s a <urn:Action> . {fallback} {shadow} }}")
            };
            format!(r#"{{ {{ SELECT ?s WHERE {{ ?s <urn:{predicate}> ?text . FILTER(isLiteral(?text) && sameTerm(?text, STR(?text)) && CONTAINS(LCASE(STR(?text)), "{word}")) }} }} {guard} }}"#)
        }).join(" UNION ");
        format!("{{ GRAPH <{graph}> {{ {branches} }} }}")
    }).join(" UNION ");
    format!("{{ SELECT DISTINCT ?s WHERE {{ {graphs} }} }}")
}

fn measure(size: usize, store: &Store, words: &[&str], stage: Stage, expected: usize) {
    let terms = words
        .iter()
        .map(|w| term(w, stage))
        .collect::<Vec<_>>()
        .join(" ");
    let q = format!(
        "SELECT DISTINCT ?s WHERE {{ {terms} FILTER(isIRI(?s)) }} ORDER BY STR(?s) LIMIT 21"
    );
    let start = Instant::now();
    let result = query(store, &q).unwrap();
    eprintln!(
        "{size} {stage:?} {words:?} {:?} rows={}",
        start.elapsed(),
        result.rows().len()
    );
    assert_eq!(result.rows().len(), expected);
    if expected == 1 {
        assert_eq!(
            result.rows()[0]["s"],
            quipu::Value::Ref(store.lookup("urn:item:1:0").unwrap().unwrap())
        );
    }
}

fn probe(size: usize) {
    let store = fixture(size);
    measure(size, &store, &TERMS, Stage::Text, 21);
    measure(size, &store, &TERMS, Stage::Identity, 2);
    for (word, count) in TERMS.iter().zip([1, 21, 21]) {
        measure(size, &store, &[word], Stage::Effective, count);
    }
    measure(size, &store, &TERMS, Stage::Effective, 1);
}

#[test]
fn indexed_search_intersection() {
    probe(12);
}

#[test]
#[ignore = "manual scaling probe"]
fn indexed_search_intersection_cost() {
    for size in [100, 500, 1000] {
        probe(size);
    }
}

#[test]
fn distinct_keeps_first_occurrences_across_mixed_bindings() {
    let store = fixture(2);
    let result = query(
        &store,
        r#"SELECT DISTINCT ?s WHERE {
        VALUES ?s { <urn:item:1:0> "same" UNDEF <urn:item:1:0> UNDEF "same" <urn:item:0:0> }
    }"#,
    )
    .unwrap();
    let rows = result.rows();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[0]["s"],
        quipu::Value::Ref(store.lookup("urn:item:1:0").unwrap().unwrap())
    );
    assert_eq!(rows[1]["s"], quipu::Value::Str("same".into()));
    assert!(!rows[2].contains_key("s"));
    assert_eq!(
        rows[3]["s"],
        quipu::Value::Ref(store.lookup("urn:item:0:0").unwrap().unwrap())
    );
}
