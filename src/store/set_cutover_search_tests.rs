//! Central searches after a real cutover: what the frozen copy may not answer.
//!
//! Each test first runs the request without the moved-graph list. That is the
//! defect: an item written after the move is "not found, complete".
use super::*;
use crate::EmbeddingProvider;
use crate::vector::KnowledgeVectorStore;
use crate::{
    tool_export, tool_hybrid_search, tool_resolve_entity, tool_search, tool_search_query,
    tool_unified_search,
};
use serde_json::Value as Json;
use std::sync::Arc;

const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const MOVED: &str = GRAPHS[0];

/// Every query text is equally close to every stored vector.
struct Flat;

impl EmbeddingProvider for Flat {
    fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
    fn dimension(&self) -> usize {
        2
    }
}

fn label(s: &mut Store, graph: &str, subject: &str, text: &str) {
    let g = if graph == crate::schema::ROOT_GRAPH_IRI {
        crate::schema::ROOT_GRAPH
    } else {
        s.graph_create(graph).unwrap()
    };
    let entity = s.intern(subject).unwrap();
    let d = Datum {
        entity,
        attribute: s.intern(LABEL).unwrap(),
        value: Value::Str(text.into()),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    s.transact_to_graph(&[d], LATER, None, Some("producer"), g)
        .unwrap();
    s.embed_entity(entity, text, &[1.0, 0.0], AT).unwrap();
}

/// Keyword search over an existing file is opt-in; the server does this once.
fn index_keywords(s: &mut Store) {
    s.search_config_mut().keyword = true;
    s.initialize_lexical_index().unwrap();
    while !s.backfill_lexical_batch(100).unwrap().complete {}
}

/// A published cutover with one item on each side of it.
struct Moved(Lab);

impl Moved {
    fn new() -> Self {
        let mut lab = Lab::prepared_filled(false, None, &|l, g| {
            let name = g.rsplit(':').next().unwrap();
            label(l, g, &format!("urn:item:{name}"), &format!("Harbor {name}"));
            if g == MOVED || g == crate::schema::ROOT_GRAPH_IRI {
                label(l, g, "urn:item:shared", "Harbor shared");
            }
        });
        lab.seal();
        assert!(lab.run(true, |_| Ok(())).unwrap().published);
        label(&mut lab.owner, MOVED, "urn:item:after", "Compass after");
        lab.legacy.set_embedding_provider(Arc::new(Flat));
        index_keywords(&mut lab.legacy);
        Self(lab)
    }

    fn store(&self) -> &Store {
        &self.0.legacy
    }

    /// What the server does at startup with the published catalog.
    fn tell(&mut self) {
        let catalog = crate::graph_catalog::GraphSetCatalog::from_json(&self.0.catalog).unwrap();
        let moved: Vec<String> = catalog.routed_members().map(Into::into).collect();
        assert_eq!(moved, GRAPHS);
        self.0.legacy.set_moved_graphs(moved);
    }
}

fn entities(answer: &Json) -> Vec<String> {
    let mut found: Vec<String> = answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["entity"].as_str().unwrap().to_owned())
        .collect();
    found.sort();
    found
}

fn assert_left_out(answer: &Json) {
    assert_eq!(answer["complete"], false, "{answer}");
    assert_eq!(answer["search_scope"]["complete"], false, "{answer}");
    assert_eq!(answer["search_scope"]["moved_graphs"], json!(GRAPHS));
}

fn assert_refused(result: Result<Json>) {
    match result {
        Err(error @ Error::GraphMoved { .. }) => {
            assert!(!error.to_string().contains('\n'));
        }
        other => panic!("expected a moved-graph refusal, got {other:?}"),
    }
}

/// `search` before the list is set, checked to be the silent empty answer.
fn silent(m: &Moved, input: &Json) {
    let answer = tool_search(m.store(), input).unwrap();
    assert_eq!(answer["count"], 0, "{answer}");
    assert_eq!(answer["complete"], true, "{answer}");
}

#[test]
fn keyword_search_of_a_moved_graph_is_refused() {
    let mut m = Moved::new();
    let request = json!({"query":"compass","mode":"keyword","graph":MOVED,"require_complete":true});
    silent(&m, &request);
    m.tell();
    assert_refused(tool_search(m.store(), &request));
    for request in [
        json!({"query":"harbor","mode":"keyword","graph":MOVED}),
        json!({"query":"harbor","mode":"keyword","graphs":[OTHER, MOVED]}),
        json!({"query":"harbor","graph":MOVED}),
        json!({"query":"harbor","mode":"hybrid","graph":MOVED}),
    ] {
        assert_refused(tool_search(m.store(), &request));
    }
}

#[test]
fn wide_keyword_searches_name_the_moved_graphs() {
    for scope in [
        json!({}),
        json!({"all_graphs":true}),
        json!({"graph":"all"}),
    ] {
        let mut m = Moved::new();
        let ask = |text: &str, complete: bool| {
            let mut input = scope.clone();
            input["query"] = json!(text);
            input["mode"] = json!("keyword");
            input["limit"] = json!(50);
            if complete {
                input["require_complete"] = json!(true);
            }
            input
        };
        silent(&m, &ask("compass", false));
        let before = tool_search(m.store(), &ask("harbor", false)).unwrap();
        assert!(entities(&before).contains(&"urn:item:a".to_owned()));
        m.tell();
        let after = tool_search(m.store(), &ask("compass", false)).unwrap();
        assert_eq!(after["count"], 0);
        assert_left_out(&after);
        let after = tool_search(m.store(), &ask("harbor", false)).unwrap();
        assert_left_out(&after);
        assert_eq!(
            entities(&after),
            ["urn:item:other", "urn:item:root", "urn:item:shared"]
        );
        assert_refused(tool_search(m.store(), &ask("harbor", true)));
        // The serial path resolves the same scope as the parallel one.
        m.0.legacy.search_config_mut().parallel = false;
        let serial = tool_search(m.store(), &ask("harbor", false)).unwrap();
        assert_left_out(&serial);
        assert_eq!(entities(&serial), entities(&after));
    }
}

#[test]
fn semantic_and_automatic_searches_name_the_moved_graphs() {
    let mut m = Moved::new();
    m.tell();
    for mode in [None, Some("semantic"), Some("hybrid")] {
        let mut input = json!({"query":"harbor","limit":50});
        if let Some(mode) = mode {
            input["mode"] = json!(mode);
        }
        let answer = tool_search(m.store(), &input).unwrap();
        assert_left_out(&answer);
        assert_eq!(
            entities(&answer),
            ["urn:item:other", "urn:item:root", "urn:item:shared"],
            "{mode:?}"
        );
    }
}

#[test]
fn hybrid_search_leaves_out_the_frozen_copy_and_says_so() {
    let mut m = Moved::new();
    let input = json!({"query":"compass","limit":50});
    let before = tool_hybrid_search(m.store(), &input).unwrap();
    assert!(entities(&before).contains(&"urn:item:a".to_owned()));
    assert!(before.get("complete").is_none() && before.get("search_scope").is_none());
    m.tell();
    let after = tool_hybrid_search(m.store(), &input).unwrap();
    assert_left_out(&after);
    assert_eq!(
        entities(&after),
        ["urn:item:other", "urn:item:root", "urn:item:shared"]
    );
    // The limit counts answered rows, not frozen ones that were dropped.
    let one = tool_hybrid_search(m.store(), &json!({"query":"x","limit":3})).unwrap();
    assert_eq!(one["count"], 3);
    assert_refused(tool_hybrid_search(
        m.store(),
        &json!({"query":"x","require_complete":true}),
    ));
    let filter = |text: String| json!({"query":"x","sparql":text});
    for text in [
        format!("SELECT ?s WHERE {{ GRAPH <{MOVED}> {{ ?s ?p ?o }} }}"),
        format!("SELECT ?s FROM <{MOVED}> WHERE {{ ?s ?p ?o }}"),
        "SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o } }".into(),
    ] {
        assert_refused(tool_hybrid_search(m.store(), &filter(text)));
    }
    let scoped = tool_hybrid_search(
        m.store(),
        &filter(format!(
            "SELECT ?s WHERE {{ GRAPH <{OTHER}> {{ ?s ?p ?o }} }}"
        )),
    )
    .unwrap();
    assert_eq!(entities(&scoped), ["urn:item:other"]);
    // Without vectors the endpoint answers lexically, under the same rule.
    m.0.legacy.conn.execute("DELETE FROM vectors", []).unwrap();
    let lexical = tool_hybrid_search(m.store(), &json!({"query":"harbor"})).unwrap();
    assert_left_out(&lexical);
    assert!(!entities(&lexical).contains(&"urn:item:a".to_owned()));
}

#[test]
fn resolve_does_not_call_a_moved_name_free() {
    let mut m = Moved::new();
    // Only the name half can answer, so the empty answer is the measured one.
    m.0.legacy.embedding_provider = None;
    let new = json!({"name":"Compass after"});
    let old = json!({"name":"Harbor a","top_k":10,"threshold":0.99});
    let before = tool_resolve_entity(m.store(), &new).unwrap();
    assert_eq!(before["count"], 0);
    assert!(before.get("complete").is_none() && before.get("search_scope").is_none());
    assert_eq!(tool_resolve_entity(m.store(), &old).unwrap()["count"], 1);
    m.tell();
    for input in [&new, &old] {
        let answer = tool_resolve_entity(m.store(), input).unwrap();
        assert_eq!(answer["count"], 0, "{answer}");
        assert_left_out(&answer);
    }
    // A label that ROOT also holds is not evidence from the frozen copy.
    let shared = json!({"name":"Harbor shared","threshold":0.99});
    let answer = tool_resolve_entity(m.store(), &shared).unwrap();
    assert_eq!(answer["candidates"][0]["iri"], "urn:item:shared");
    assert_refused(tool_resolve_entity(
        m.store(),
        &json!({"name":"Harbor shared","require_complete":true}),
    ));
    // The embedding half follows the same rule.
    m.0.legacy.set_embedding_provider(Arc::new(Flat));
    let answer = tool_resolve_entity(m.store(), &json!({"name":"zzz","top_k":10})).unwrap();
    let iris: Vec<&str> = answer["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["iri"].as_str().unwrap())
        .collect();
    assert_eq!(iris, ["urn:item:other", "urn:item:root", "urn:item:shared"]);
}

#[test]
fn seeded_unified_and_node_searches_follow_the_same_rule() {
    let mut m = Moved::new();
    m.tell();
    let seeded = |sparql: &str, options: Json| json!({"query":"harbor","sparql":sparql,"query_options":options});
    let root = "SELECT ?s ?l WHERE { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?l }";
    let answer = tool_search_query(m.store(), &seeded(root, json!({}))).unwrap();
    assert_left_out(&answer);
    assert!(answer["seeds"].as_array().unwrap().len() == 3, "{answer}");
    assert_refused(tool_search_query(
        m.store(),
        &seeded(root, json!({"graph":MOVED})),
    ));
    assert_refused(tool_search_query(
        m.store(),
        &seeded(
            &format!("SELECT ?s WHERE {{ GRAPH <{MOVED}> {{ ?s ?p ?o }} }}"),
            json!({}),
        ),
    ));

    let answer = tool_unified_search(m.store(), &json!({"query":"zzz","limit":50})).unwrap();
    assert_left_out(&answer);
    assert_eq!(
        entities(&answer),
        ["urn:item:other", "urn:item:root", "urn:item:shared"]
    );
    let answer = crate::mcp::graphiti::tool_search_nodes(
        m.store(),
        &json!({"query":"zzz","max_results":50}),
    )
    .unwrap();
    assert_left_out(&answer);
    assert_eq!(answer["count"], 3, "{answer}");
}

#[test]
fn reads_that_select_one_graph_refuse_a_moved_one() {
    let mut m = Moved::new();
    assert_eq!(
        tool_export(m.store(), &json!({"graph":MOVED})).unwrap()["triples"],
        2
    );
    m.tell();
    assert_refused(tool_export(m.store(), &json!({"graph":MOVED})));
    assert_refused(tool_export(
        m.store(),
        &json!({"construct":format!("CONSTRUCT {{ ?s ?p ?o }} FROM <{MOVED}> WHERE {{ ?s ?p ?o }}")}),
    ));
    assert_refused(crate::graph::tool_project(
        &mut m.0.legacy,
        &json!({"graph":MOVED}),
    ));
    let share = crate::share::ShareOptions {
        scope: crate::share::ShareScope::Graph(MOVED.into()),
        no_shapes: true,
        ..Default::default()
    };
    assert!(matches!(
        crate::share::share_payload(m.store(), &share, 1 << 20),
        Err(Error::GraphMoved { .. })
    ));
    assert_eq!(
        tool_export(m.store(), &json!({"graph":OTHER})).unwrap()["triples"],
        1
    );
}

#[test]
fn a_dataset_or_default_list_with_a_moved_member_is_not_silent() {
    let mut m = Moved::new();
    m.0.legacy.search_config_mut().default_graphs = vec![MOVED.into(), OTHER.into()];
    m.tell();
    let input = json!({"query":"harbor","mode":"keyword"});
    let answer = tool_search(m.store(), &input).unwrap();
    assert_eq!(entities(&answer), ["urn:item:other"]);
    assert_eq!(answer["search_scope"]["moved_graphs"], json!([MOVED]));
    assert_eq!(answer["complete"], false);
    m.0.legacy.search_config_mut().default_graphs = vec![MOVED.into()];
    assert_refused(tool_search(m.store(), &input));
    // An operator's exclusion is its own reason to skip a graph.
    m.0.legacy.search_config_mut().default_graphs = Vec::new();
    m.0.legacy.search_config_mut().exclude_graphs = GRAPHS.map(Into::into).into();
    let answer = tool_search(m.store(), &input).unwrap();
    assert_eq!(answer["complete"], true);
    assert!(answer["search_scope"].get("moved_graphs").is_none());
}

#[test]
fn a_search_of_unmoved_graphs_answers_the_same_bytes() {
    let mut m = Moved::new();
    let requests = [
        json!({"query":"harbor","mode":"keyword","graph":OTHER,"require_complete":true}),
        json!({"query":"harbor","mode":"semantic","graph":OTHER}),
        json!({"query":"harbor","mode":"hybrid","graphs":[OTHER,crate::schema::ROOT_GRAPH_IRI]}),
        json!({"query":"harbor","graph":crate::schema::ROOT_GRAPH_IRI}),
    ];
    let ask = |m: &Moved| -> Vec<String> {
        requests
            .iter()
            .map(|input| tool_search(m.store(), input).unwrap().to_string())
            .collect()
    };
    let before = ask(&m);
    m.tell();
    // Timings differ from run to run; nothing else may.
    assert_eq!(before.iter().map(timeless).collect::<Vec<_>>(), {
        ask(&m).iter().map(timeless).collect::<Vec<_>>()
    });
}

fn timeless(text: &String) -> Json {
    fn strip(value: &mut Json) {
        match value {
            Json::Object(map) => {
                map.retain(|key, _| !key.ends_with("_ms"));
                map.values_mut().for_each(strip);
            }
            Json::Array(rows) => rows.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value = serde_json::from_str(text).unwrap();
    strip(&mut value);
    value
}

#[test]
fn without_graph_sets_the_answers_keep_their_exact_shape() {
    let mut store = Store::open_in_memory().unwrap();
    label(&mut store, OTHER, "urn:item:other", "Harbor other");
    index_keywords(&mut store);
    let answer = tool_search(&store, &json!({"query":"harbor","mode":"keyword"})).unwrap();
    assert_eq!(answer["complete"], true);
    assert_eq!(
        answer["search_scope"],
        json!({
            "selection":"default", "default_graphs":[], "default_graphs_unregistered":[],
            "default":"all", "default_source":"store_default",
            "graphs":[crate::schema::ROOT_GRAPH_IRI, OTHER],
            "excluded_graphs":[], "excluded_graph_prefixes":[], "prefix_excluded":0,
            "named_vectors_enabled":true, "index_completeness":"not_certified",
            "remote_endpoints":"not_searched"
        })
    );
    let answer = tool_resolve_entity(&store, &json!({"name":"Harbor other"})).unwrap();
    assert_eq!(
        answer,
        json!({
            "has_matches":true, "count":1, "vector_scope":{"kind":"whole_store"},
            "candidates":[{"iri":"urn:item:other","score":1.0,"matched_on":"canonical_name:exact"}]
        })
    );
    let answer = tool_hybrid_search(&store, &json!({"embedding":[1.0,0.0],"limit":1})).unwrap();
    assert_eq!(
        answer,
        json!({
            "results":[{"entity":"urn:item:other","text":"Harbor other","score":1.0,
                "source":"knowledge","valid_from":AT,"valid_to":null}],
            "count":1, "sparql_candidates":null, "pushdown_filter":null,
            "embeddings":{"configured":false,"embedded_entities":1}
        })
    );
}
