use std::sync::Arc;

use super::*;
use crate::embedding::EmbeddingProvider;
use crate::mcp::tools::search_fusion::exact_name::lookup::names;
use crate::mcp::tools::search_fusion::{dispatch_search_fusion, fusion_with_candidates};

pub(super) const AT: &str = "2026-12-01T00:00:00Z";
pub(super) const NODE: &str = "https://example.org/n1";

/// Bag of known words. Text that only repeats a word is nearest to that word.
struct Words;
impl EmbeddingProvider for Words {
    fn dimension(&self) -> usize {
        4
    }
    fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        let mut out = vec![0.01; 4];
        for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
            match word {
                "alpha" => out[0] += 1.0,
                "host" => out[1] += 1.0,
                "" => {}
                _ => out[2] += 1.0,
            }
        }
        Ok(out)
    }
}

pub(super) fn write(store: &mut Store, graph: i64, turtle: &str) {
    let turtle = format!(
        "@prefix ex: <https://example.org/> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{turtle}"
    );
    crate::rdf::ingest_rdf_to_graph(
        store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        graph,
    )
    .unwrap();
}

pub(super) fn prepare(mut store: Store) -> Store {
    store.set_base_ns("https://example.org/");
    store.search_config_mut().keyword = true;
    store.search_config_mut().hybrid = true;
    store.search_config_mut().named_graphs = true;
    store.set_embedding_provider(Arc::new(Words));
    store.embedding_config_mut().auto_embed = true;
    store.initialize_lexical_index().unwrap();
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    store
}

pub(super) const HOST: &str = "ex:n1 a ex:Host ; rdfs:label \"alpha\" ; \
     rdfs:comment \"Runs the scheduled jobs and keeps the backup copies\" .";

pub(super) fn chunks(from: usize, to: usize) -> String {
    (from..to)
        .map(|i| {
            format!(
                "ex:chunk-{i} a ex:Chunk ; rdfs:label \"alpha alpha part {i}\" ; \
                 rdfs:comment \"{}\" .\n",
                "alpha ".repeat(30)
            )
        })
        .collect()
}

fn fixture() -> Store {
    let mut store = prepare(Store::open_in_memory_test_ns().unwrap());
    write(&mut store, 0, &format!("{HOST}\n{}", chunks(0, 60)));
    store
}

fn request(query: &str) -> JsonValue {
    json!({"query": query, "mode": "hybrid", "limit": 50, "verbose": true, "graph": "urn:quipu:graph:root"})
}

fn entities(response: &JsonValue) -> Vec<String> {
    response["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["entity"].as_str().unwrap().to_owned())
        .collect()
}

fn ranked(store: &Store, input: &JsonValue) -> JsonValue {
    fusion_with_candidates(store, input, None).unwrap()
}

#[test]
fn exact_name_is_first_in_one_graph() {
    let store = fixture();
    // Control: ranking alone does not return the node in the first 50 rows.
    let before = entities(&ranked(&store, &request("alpha")));
    assert_eq!(before.len(), 50);
    assert!(!before.contains(&NODE.to_owned()), "{before:?}");

    for mode in ["hybrid", "keyword", "semantic"] {
        for query in ["alpha", "ALPHA", " Alpha ", "alpha host", "Server alpha"] {
            let mut input = request(query);
            input["mode"] = json!(mode);
            let out = dispatch_search_fusion(&store, &input).unwrap();
            let first = &out["results"][0];
            assert_eq!(first["entity"], NODE, "{mode} {query}");
            assert_eq!(out["count"], out["results"].as_array().unwrap().len());
            let text = first["text"].as_str().unwrap();
            assert!(text.contains("Host") && text.contains("backup"), "{text}");
            if mode != "keyword" {
                assert!(first["similarity"].is_f64(), "{first}");
            }
        }
    }
    let out = dispatch_search_fusion(&store, &request("alpha")).unwrap();
    assert_eq!(out["count"], 50);
    assert_eq!(out["results"][0]["exact_name"], "query");
    assert_eq!(entities(&out)[1..], before[..49]);
    let scores: Vec<_> = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["score"].as_f64().unwrap())
        .collect();
    assert!(scores.is_sorted_by(|a, b| a >= b), "{scores:?}");
    let out = dispatch_search_fusion(&store, &request("alpha host")).unwrap();
    assert_eq!(out["results"][0]["exact_name"], "query_without_type_word");
}

#[test]
fn exact_name_is_first_across_five_graphs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.db");
    let mut store = prepare(Store::open(path.to_str().unwrap()).unwrap());
    write(&mut store, 0, &chunks(0, 60));
    let mut graphs = vec!["urn:quipu:graph:root".to_owned()];
    for g in 1..5 {
        let iri = format!("urn:example:g{g}");
        let id = store.graph_create(&iri).unwrap();
        write(&mut store, id, &chunks(g * 100, g * 100 + 60));
        if g == 3 {
            write(&mut store, id, HOST);
        }
        graphs.push(iri);
    }
    for query in ["alpha", "alpha host"] {
        let input = json!({"query": query, "graphs": graphs, "limit": 50, "verbose": true});
        let out = crate::tool_search(&store, &input).unwrap();
        assert_eq!(
            out["search_scope"]["searched"], 5,
            "{}",
            out["search_scope"]
        );
        assert_eq!(out["results"][0]["entity"], NODE, "{query}");
        assert_eq!(out["results"][0]["graph"], "urn:example:g3");
        assert_eq!(out["count"], 50);
        assert!(out["results"][1]["exact_name"].is_null());
    }
    // An excluded graph supplies no name, and the other rows keep their order.
    let input = json!({"query": "alpha", "limit": 50, "verbose": true,
        "graphs": ["urn:quipu:graph:root", "urn:example:g3"]});
    store.search_config_mut().exclude_graphs = vec!["urn:example:g3".into()];
    let out = crate::tool_search(&store, &input).unwrap();
    assert!(!entities(&out).contains(&NODE.to_owned()));
    assert_eq!(entities(&out), entities(&ranked(&store, &request("alpha"))));
}

#[test]
fn a_query_that_names_nothing_is_unchanged() {
    let store = fixture();
    for mode in ["hybrid", "keyword", "semantic"] {
        for query in [
            "alpha part",
            "scheduled jobs",
            "host",
            "alpha alpha",
            "backup host",
            "\"alpha part\"",
        ] {
            let mut input = request(query);
            input["mode"] = json!(mode);
            assert_eq!(
                dispatch_search_fusion(&store, &input).unwrap(),
                ranked(&store, &input),
                "{mode} {query}"
            );
        }
    }
}

#[test]
fn a_name_outside_the_selected_graph_or_type_changes_nothing() {
    let mut store = prepare(Store::open_in_memory_test_ns().unwrap());
    write(&mut store, 0, &chunks(0, 60));
    let hidden = store.graph_create("urn:example:hidden").unwrap();
    write(&mut store, hidden, HOST);
    let input = request("alpha");
    assert_eq!(
        dispatch_search_fusion(&store, &input).unwrap(),
        ranked(&store, &input)
    );
    let mut typed = request("alpha");
    typed["graph"] = json!("urn:example:hidden");
    typed["entity_type"] = json!("https://example.org/Chunk");
    assert!(entities(&dispatch_search_fusion(&store, &typed).unwrap()).is_empty());
    typed["entity_type"] = json!("https://example.org/Host");
    assert_eq!(
        entities(&dispatch_search_fusion(&store, &typed).unwrap()),
        [NODE]
    );
}

#[test]
fn nodes_with_one_name_keep_their_order() {
    let mut store = fixture();
    write(
        &mut store,
        0,
        "ex:n0 a ex:Service ; rdfs:label \"Alpha\" ; rdfs:comment \"alpha\" .\n\
         ex:n2 a ex:Host ; rdfs:label \"ALPHA\" ; rdfs:comment \"Some other machine text\" .",
    );
    let mut input = request("alpha");
    input["limit"] = json!(200);
    let named = |out: &JsonValue| -> Vec<String> {
        entities(out)
            .into_iter()
            .filter(|e| ["n0", "n1", "n2"].contains(&local_part(e)))
            .collect()
    };
    let before = named(&ranked(&store, &input));
    assert_eq!(before.len(), 3);
    let out = dispatch_search_fusion(&store, &input).unwrap();
    assert_eq!(entities(&out)[..3], before[..]);
}

#[test]
fn last_iri_part_and_mixed_case_names_match() {
    let mut store = fixture();
    write(
        &mut store,
        0,
        "<https://other.example/things/WebAlpha> a ex:Host ; rdfs:comment \"alpha front end\" .\n\
         ex:n3 a ex:Host ; rdfs:label \"McAlpha Two\" ; rdfs:comment \"x\" .\n\
         ex:n4 a ex:Host ; <http://www.w3.org/2004/02/skos/core#prefLabel> \"Beta\"@en .",
    );
    for (query, wanted) in [
        ("webalpha", "https://other.example/things/WebAlpha"),
        ("WebAlpha server", "https://other.example/things/WebAlpha"),
        ("mcalpha  TWO", "https://example.org/n3"),
        ("beta", "https://example.org/n4"),
        ("n1", NODE),
    ] {
        for mode in ["hybrid", "keyword"] {
            let mut input = request(query);
            input["mode"] = json!(mode);
            let out = dispatch_search_fusion(&store, &input).unwrap();
            assert_eq!(out["results"][0]["entity"], wanted, "{mode} {query}");
            assert!(out["results"][0]["exact_name"].is_string());
        }
    }
}

#[test]
fn a_named_node_without_a_vector_is_added_only_to_ranked_keyword_evidence() {
    let store = fixture();
    let id = store.lookup(NODE).unwrap().unwrap();
    store
        .conn
        .execute("DELETE FROM vectors WHERE entity_id=?1", [id])
        .unwrap();
    let out = crate::tool_search(&store, &request("alpha")).unwrap();
    assert_eq!(out["results"][0]["entity"], NODE);
    assert!(out["results"][0]["similarity"].is_null());
    assert_eq!(
        out["context_results"][0]["entity"], NODE,
        "{}",
        out["context"]
    );
    let mut input = request("alpha");
    input["mode"] = json!("semantic");
    assert_eq!(
        dispatch_search_fusion(&store, &input).unwrap(),
        ranked(&store, &input)
    );
}

#[test]
fn an_added_row_is_usable_when_every_row_is_named() {
    let mut store = prepare(Store::open_in_memory_test_ns().unwrap());
    let twins: String = (0..5)
        .map(|i| format!("ex:t{i} a ex:Host ; rdfs:label \"alpha\" .\n"))
        .collect();
    write(&mut store, 0, &twins);
    store.search_config_mut().oversample_factor = 1;
    store.search_config_mut().max_limit = 5;
    store.conn.execute("DELETE FROM vectors", []).unwrap();
    let mut input = request("alpha");
    input["limit"] = json!(5);
    let out = crate::tool_search(&store, &input).unwrap();
    assert_eq!(out["count"], 5);
    assert_eq!(out["context"]["admitted_count"], 5, "{out}");
}

#[test]
fn a_withdrawn_name_matches_only_at_its_time() {
    let store = fixture();
    let id = store.lookup(NODE).unwrap().unwrap();
    store
        .conn
        .execute(
            "UPDATE facts SET valid_to='2026-12-05T00:00:00Z' WHERE e=?1",
            [id],
        )
        .unwrap();
    let mut input = request("alpha");
    input["mode"] = json!("keyword");
    let now = dispatch_search_fusion(&store, &input).unwrap();
    assert_eq!(now, ranked(&store, &input));
    input["valid_at"] = json!("2026-12-03T00:00:00Z");
    let then = dispatch_search_fusion(&store, &input).unwrap();
    assert_eq!(then["results"][0]["entity"], NODE);
}

#[test]
fn literal_fallback_puts_the_name_first() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.search_config_mut().keyword = false;
    write(&mut store, 0, &format!("{HOST}\n{}", chunks(0, 60)));
    let mut input = request("alpha");
    input.as_object_mut().unwrap().remove("mode");
    let out = crate::tool_search(&store, &input).unwrap();
    assert_eq!(out["ranking"], "lexical");
    assert_eq!(out["results"][0]["entity"], NODE);
    assert_eq!(out["count"], 50);
}

#[test]
fn label_lookup_seeks_an_index() {
    let store = fixture();
    let plan: Vec<String> = store
        .conn
        .prepare(
            "EXPLAIN QUERY PLAN SELECT e FROM facts WHERE v=?1 AND a=?2 AND e>?3 ORDER BY e LIMIT 1",
        )
        .unwrap()
        .query_map(rusqlite::params![Vec::<u8>::new(), 1, 1], |r| r.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(plan[0].contains("(v=? AND a=? AND e>?)"), "{plan:?}");
}

#[test]
fn names_drop_only_one_type_word() {
    let only = |query| -> Vec<String> { names(query).into_iter().map(|(n, _)| n).collect() };
    assert_eq!(only("alpha"), ["alpha"]);
    assert_eq!(only("host"), ["host"]);
    assert_eq!(only("alpha Host"), ["alpha Host", "alpha"]);
    assert_eq!(only("the alpha host logs"), ["the alpha host logs"]);
    assert_eq!(only("service host"), ["service host", "service", "host"]);
    assert!(only(" ").is_empty() && only(&"x".repeat(600)).is_empty());
}
