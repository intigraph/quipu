//! Semantic search admits a node by its exact name when its vector is far from
//! the query, and admits nothing else that way.
use super::tests::{HOST, NODE, prepare, write};
use super::*;
use crate::mcp::tools::search_confidence::valid_admitted_row;
use crate::search_outcome::{Operation, Outcome, classify};

const FLOOR: f64 = 0.52;
const SIMILAR: &str = "ex:n7 a ex:Host ; rdfs:label \"alpha two\" ; \
     rdfs:comment \"Runs other scheduled jobs and keeps more backup copies\" .\n\
     ex:alphabet a ex:Host ; rdfs:comment \"Lists every letter in the usual order\" .";

fn store(turtle: &str) -> Store {
    let mut store = prepare(Store::open_in_memory_test_ns().unwrap());
    write(&mut store, 0, turtle);
    store
}

fn semantic(query: &str) -> JsonValue {
    json!({"query": query, "mode": "semantic", "limit": 20, "verbose": true,
        "graph": "urn:quipu:graph:root"})
}

fn admitted(out: &JsonValue) -> Vec<&str> {
    let rows = out["context_results"].as_array().unwrap();
    rows.iter().map(|r| r["entity"].as_str().unwrap()).collect()
}

/// What native MCP returns for `out`. It refuses rows that it cannot validate.
#[cfg(feature = "mcp")]
fn projected(out: &JsonValue) -> JsonValue {
    let view = crate::mcp_transport::search_context::render_for(&out.to_string(), false);
    serde_json::from_str(&view.unwrap()).unwrap()
}

/// Every consumer of the contract must read `out` as usable context.
fn assert_consumers_accept(out: &JsonValue) {
    assert_eq!(classify(Operation::Search, out).outcome, Outcome::Hits);
    #[cfg(feature = "mcp")]
    {
        let view = projected(out);
        assert_eq!(admitted(&view), admitted(out));
        assert_eq!(
            view["context"]["name_evidence"],
            out["context"]["name_evidence"]
        );
    }
}

#[test]
fn an_exact_name_below_the_floor_is_admitted_alone() {
    let store = store(&format!("{HOST}\n{SIMILAR}"));
    for query in ["alpha", "ALPHA", "alpha host"] {
        let out = crate::tool_search(&store, &semantic(query)).unwrap();
        assert!(out["count"].as_u64().unwrap() > 1, "{out}");
        assert_eq!(admitted(&out), [NODE], "{query}: {}", out["context"]);
        // The row is unchanged: its own cosine is still below the floor.
        assert_eq!(out["context_results"][0], out["results"][0]);
        assert!(out["results"][0]["similarity"].as_f64().unwrap() < FLOOR);
        assert!(out["results"][0]["exact_name"].is_string());
        assert_eq!(out["context"]["similarity_floor"], FLOOR);
        assert_eq!(
            out["context"]["name_evidence"],
            json!({"rule": "exact-name/v1", "admitted_count": 1})
        );
        assert_consumers_accept(&out);
    }
}

#[test]
fn a_similar_name_is_refused() {
    let store = store(SIMILAR);
    for query in ["alpha", "alphabets", "alpha alpha"] {
        let out = crate::tool_search(&store, &semantic(query)).unwrap();
        assert_eq!(out["count"], 2, "{out}");
        assert_eq!(out["context"]["outcome"], "NO CONTEXT", "{query}: {out}");
        assert!(out["context"].get("name_evidence").is_none());
    }
}

#[test]
fn nodes_with_one_exact_name_are_both_admitted() {
    let store = store(&format!(
        "{HOST}\n{SIMILAR}\nex:n8 a ex:Service ; rdfs:label \"Alpha\" ; \
         rdfs:comment \"Serves the public pages for all of the readers\" ."
    ));
    let out = crate::tool_search(&store, &semantic("alpha")).unwrap();
    let mut found = admitted(&out);
    found.sort_unstable();
    assert_eq!(found, [NODE, "https://example.org/n8"]);
    assert_eq!(out["context"]["name_evidence"]["admitted_count"], 2);
}

#[test]
fn hybrid_and_keyword_answers_do_not_use_name_evidence() {
    let store = store(&format!("{HOST}\n{SIMILAR}"));
    for mode in ["hybrid", "keyword"] {
        let mut input = semantic("alpha");
        input["mode"] = json!(mode);
        let out = crate::tool_search(&store, &input).unwrap();
        assert!(admitted(&out).contains(&NODE), "{mode}: {out}");
        assert!(out["context"].get("name_evidence").is_none(), "{mode}");
    }
}

#[test]
fn automatic_semantic_search_keeps_the_named_row_beside_literal_matches() {
    let mut store = store(&format!("{HOST}\n{SIMILAR}"));
    store.search_config_mut().hybrid = false;
    let id = store.lookup("https://example.org/n7").unwrap().unwrap();
    let unembed = "DELETE FROM vectors WHERE entity_id=?1";
    store.conn.execute(unembed, [id]).unwrap();
    let mut input = semantic("alpha");
    input.as_object_mut().unwrap().remove("mode");
    let out = crate::tool_search(&store, &input).unwrap();
    assert_eq!(out["retrieval"]["mode"], "mixed", "{out}");
    let rows = out["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{out}");
    assert_eq!(rows[0]["entity"], NODE);
    assert!(rows[0]["similarity"].as_f64().unwrap() < FLOOR);
    assert_eq!(rows[1]["evidence_mode"], "lexical");
    assert_eq!(
        out["semantic_context"]["name_evidence"]["admitted_count"],
        1
    );
    #[cfg(feature = "mcp")]
    assert_eq!(projected(&out)["results"].as_array().unwrap().len(), 2);
}

/// A file-backed store, so that several graphs run as parallel shards.
fn two_graphs() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.db");
    let mut store = prepare(Store::open(path.to_str().unwrap()).unwrap());
    write(&mut store, 0, SIMILAR);
    for (graph, data) in [
        ("urn:example:holds", HOST),
        (
            "urn:example:other",
            "ex:n9 a ex:Host ; rdfs:label \"beta\" .",
        ),
    ] {
        let id = store.graph_create(graph).unwrap();
        write(&mut store, id, data);
    }
    (dir, store)
}

fn across(graphs: &[&str]) -> JsonValue {
    json!({"query": "alpha", "mode": "semantic", "limit": 20, "verbose": true, "graphs": graphs})
}

#[test]
fn parallel_graphs_admit_only_the_named_row() {
    let (_dir, store) = two_graphs();
    for graphs in [
        &["urn:example:holds"][..],
        &[
            "urn:quipu:graph:root",
            "urn:example:holds",
            "urn:example:other",
        ],
    ] {
        let out = crate::tool_search(&store, &across(graphs)).unwrap();
        assert_eq!(out["shard_fusion"], "rrf");
        assert_eq!(admitted(&out), [NODE], "{}", out["context"]);
        assert_eq!(out["context_results"][0]["graph"], "urn:example:holds");
        assert!(out["results"][0]["similarity"].as_f64().unwrap() < FLOOR);
        assert_eq!(out["context"]["name_evidence"]["admitted_count"], 1);
        assert_consumers_accept(&out);
    }
}

#[test]
fn a_name_outside_the_scope_or_time_is_refused() {
    let (_dir, mut store) = two_graphs();
    let refused = |store: &Store, input: &JsonValue| {
        let out = crate::tool_search(store, input).unwrap();
        assert_eq!(out["context"]["outcome"], "NO CONTEXT", "{input}: {out}");
        assert!(!out.to_string().contains(NODE), "{input}: {out}");
    };
    let selected = ["urn:quipu:graph:root", "urn:example:other"];
    refused(&store, &across(&selected));
    refused(&store, &across(&selected[..1]));
    let mut typed = across(&["urn:example:holds", "urn:example:other"]);
    typed["entity_type"] = json!("https://example.org/Service");
    refused(&store, &typed);

    // An operator exclusion wins over the request's own selection.
    let all = [selected[0], selected[1], "urn:example:holds"];
    store.search_config_mut().exclude_graphs = vec!["urn:example:holds".into()];
    refused(&store, &across(&all));
    store.search_config_mut().exclude_graphs.clear();
    let out = crate::tool_search(&store, &across(&all)).unwrap();
    assert_eq!(admitted(&out), [NODE]);

    // A withdrawn node keeps its vector here, and its name still counts no more.
    let id = store.lookup(NODE).unwrap().unwrap();
    let withdraw = "UPDATE facts SET valid_to='2026-12-05T00:00:00Z' WHERE e=?1";
    store.conn.execute(withdraw, [id]).unwrap();
    refused(&store, &across(&all));
}

#[test]
fn an_altered_name_row_is_not_valid_context() {
    let store = store(&format!("{HOST}\n{SIMILAR}"));
    let out = crate::tool_search(&store, &semantic("alpha")).unwrap();
    let (context, row) = (&out["context"], &out["context_results"][0]);
    assert!(valid_admitted_row(context, row));
    for (key, value) in [
        ("exact_name", json!(null)),
        ("exact_name", json!("nearly")),
        ("similarity", json!(null)),
        ("similarity", json!(7)),
        ("ranking_reason", json!("hybrid")),
        ("evidence_mode", json!("lexical")),
    ] {
        let mut bad = row.clone();
        bad[key] = value;
        assert!(!valid_admitted_row(context, &bad), "{key}: {bad}");
    }
    let mut renamed = row.clone();
    renamed["text"] = json!("beta");
    assert!(!valid_admitted_row(context, &renamed));
    for (key, value) in [
        ("name_evidence", json!(null)),
        ("name_evidence", json!({"rule": "exact-name/v2"})),
        ("query_terms", json!([])),
        ("query_terms", json!("alpha")),
        ("required_identifiers", json!(null)),
        ("similarity_floor", json!(0.1)),
        ("admission", json!("hybrid-ranked-terms/v1")),
        ("admission", json!(7)),
    ] {
        let mut bad = context.clone();
        bad[key] = value;
        assert!(!valid_admitted_row(&bad, row), "{key}: {bad}");
    }
}
