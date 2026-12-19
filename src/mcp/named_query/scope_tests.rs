//! An explicit `graph` on a named query binds that graph or refuses.
//!
//! Two disjoint graphs, `A` and `B`, each hold one value for the same subject,
//! and ROOT holds a third. A stored query defaults to a dataset over `A`.
use serde_json::{Value, json};

use super::tool_ask;
use crate::Store;
use crate::store::datasets::DatasetMember;
use crate::store::queries::StoredQuery;

const A: &str = "urn:test:graph-a";
const B: &str = "urn:test:graph-b";
const DS_A: &str = "urn:test:dataset-a";
const DS_B: &str = "urn:test:dataset-b";

fn write(store: &mut Store, graph: i64, value: &str) {
    let ttl = format!("<urn:test:item> <urn:test:value> \"{value}\" .");
    crate::rdf::ingest_rdf_to_graph(
        store,
        ttl.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-12-19T00:00:00Z",
        None,
        None,
        graph,
    )
    .unwrap();
}

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    write(&mut store, 0, "root");
    for (graph, value) in [(A, "a"), (B, "b")] {
        let g = store.graph_create(graph).unwrap();
        write(&mut store, g, value);
    }
    for (ds, graph) in [(DS_A, A), (DS_B, B)] {
        store
            .dataset_create(
                ds,
                &[DatasetMember::new(graph)],
                "2026-12-19T00:00:01Z",
                None,
            )
            .unwrap();
    }
    let query = StoredQuery {
        name: "scoped_values".into(),
        description: "values of the test item".into(),
        template: "SELECT ?v WHERE { <urn:test:item> <urn:test:value> ?v }".into(),
        dataset: Some(DS_A.into()),
        params: Vec::new(),
    };
    store.query_load(&query, "2026-12-19T00:00:02Z").unwrap();
    let mut unscoped = query;
    unscoped.name = "root_values".into();
    unscoped.dataset = None;
    store.query_load(&unscoped, "2026-12-19T00:00:02Z").unwrap();
    store
}

fn values(store: &Store, input: &Value) -> Vec<String> {
    let out = tool_ask(store, input).unwrap();
    let mut values: Vec<String> = out["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["v"].as_str().unwrap().to_string())
        .collect();
    values.sort();
    values
}

fn refusal(store: &Store, input: &Value) -> String {
    tool_ask(store, input).unwrap_err().to_string()
}

#[test]
fn omitted_graph_keeps_the_stored_dataset_default() {
    let store = fixture();
    assert_eq!(values(&store, &json!({"name": "scoped_values"})), ["a"]);
    assert_eq!(
        values(&store, &json!({"name": "scoped_values", "graph": null})),
        ["a"]
    );
    assert_eq!(values(&store, &json!({"name": "root_values"})), ["root"]);
}

#[test]
fn explicit_graph_binds_the_named_graph_instead_of_dropping_the_default() {
    let store = fixture();
    // The regression: `graph: B` used to drop DS_A and answer from ROOT.
    assert_eq!(
        values(&store, &json!({"name": "scoped_values", "graph": B})),
        ["b"]
    );
    assert_eq!(
        values(&store, &json!({"name": "scoped_values", "graph": A})),
        ["a"]
    );
    // An unscoped stored query and a builtin bind the graph too.
    assert_eq!(
        values(&store, &json!({"name": "root_values", "graph": B})),
        ["b"]
    );
    let builtin = tool_ask(
        &store,
        &json!({"name": "entity_facts", "graph": B, "params": {"entity": "urn:test:item"}}),
    )
    .unwrap();
    let objects: Vec<&str> = builtin["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["o"].as_str())
        .collect();
    assert_eq!(objects, ["b"], "{builtin}");
}

#[test]
fn explicit_dataset_and_root_selections_bind() {
    let store = fixture();
    assert_eq!(
        values(&store, &json!({"name": "scoped_values", "graph": DS_B})),
        ["b"]
    );
    assert_eq!(
        values(
            &store,
            &json!({"name": "scoped_values", "graph": crate::schema::ROOT_GRAPH_IRI})
        ),
        ["root"]
    );
}

#[test]
fn unsupported_selections_refuse_without_widening() {
    let store = fixture();
    let unknown = refusal(
        &store,
        &json!({"name": "scoped_values", "graph": "urn:test:missing"}),
    );
    assert!(
        unknown.contains("unknown graph: urn:test:missing"),
        "{unknown}"
    );
    // An entity IRI is interned but is not a graph.
    let entity = refusal(
        &store,
        &json!({"name": "scoped_values", "graph": "urn:test:item"}),
    );
    assert!(entity.contains("unknown graph"), "{entity}");
    for graph in [json!(""), json!("not an iri"), json!([A]), json!(7)] {
        let err = refusal(&store, &json!({"name": "scoped_values", "graph": graph}));
        assert!(err.contains("graph"), "{graph}: {err}");
    }
    for (key, value) in [
        ("graphs", json!([A, B])),
        ("fork", json!("f")),
        ("include_kinds", json!(["cold"])),
    ] {
        let err = refusal(&store, &json!({"name": "scoped_values", key: value}));
        assert!(err.contains(&format!("does not support '{key}'")), "{err}");
    }
}
