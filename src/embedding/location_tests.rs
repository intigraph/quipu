use super::*;
use crate::rdf::ingest_rdf;
use crate::vector::KnowledgeVectorStore;

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("http://example.org/");
    ingest_rdf(
        &mut store,
        r#"@prefix ex: <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:ct a ex:LXCContainer ; rdfs:label "CT 205" ;
    rdfs:comment "automation" ; ex:runs_on ex:host .
ex:other a ex:LXCContainer ; rdfs:label "CT 206" ;
    rdfs:comment "automation" ; ex:hosted_on ex:elsewhere .
ex:LXCContainer rdfs:label "container" .
ex:host rdfs:label "koror" ; rdfs:comment "host-secret" ; ex:runs_on ex:rack .
ex:rack rdfs:label "rack-secret" .
ex:elsewhere rdfs:label "another-host" ."#
            .as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    store
}

// A deterministic term encoder isolates text construction from model quality.
fn encode(text: &str) -> Vec<f32> {
    let text = text.to_lowercase();
    ["koror", "automation", "container"]
        .iter()
        .map(|term| f32::from(text.contains(term)))
        .collect()
}

#[test]
fn location_text_ranks_container_on_requested_host() {
    let store = fixture();
    let ct = store.lookup("http://example.org/ct").unwrap().unwrap();
    for name in ["ct", "other", "host"] {
        let id = store
            .lookup(&format!("http://example.org/{name}"))
            .unwrap()
            .unwrap();
        let text = build_entity_text(&store, id).unwrap();
        store
            .embed_entity(id, &text, &encode(&text), "2026-01-01")
            .unwrap();
    }
    let text = build_entity_text(&store, ct).unwrap();
    assert!(text.contains("type: container"), "{text}");
    assert!(text.contains("koror"), "{text}");
    assert!(!text.contains("host-secret"));
    assert!(!text.contains("rack-secret"));
    let hits = store
        .vector_search(&encode("koror automation container"), 3, None)
        .unwrap();
    assert_eq!(hits[0].entity_id, ct);
    assert!(hits[0].score > hits[1].score);
}

#[test]
fn location_predicate_exclusion_removes_host_label() {
    let mut store = fixture();
    store
        .embedding_config_mut()
        .exclude_predicates
        .push("http://example.org/runs_on".into());
    let ct = store.lookup("http://example.org/ct").unwrap().unwrap();
    assert!(!build_entity_text(&store, ct).unwrap().contains("koror"));
    let other = store.lookup("http://example.org/other").unwrap().unwrap();
    assert!(
        build_entity_text(&store, other)
            .unwrap()
            .contains("another-host")
    );
}

#[test]
fn location_labels_stay_in_the_selected_graph() {
    let mut store = fixture();
    let graph = store.graph_create("urn:test:locations").unwrap();
    crate::rdf::ingest_rdf_to_graph(
        &mut store,
        r#"@prefix ex: <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:ct a ex:LXCContainer ; rdfs:label "named CT" ; ex:runs_on ex:host .
ex:host rdfs:label "named-host" .
ex:LXCContainer rdfs:label "named-type" ."#
            .as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-02",
        None,
        None,
        graph,
    )
    .unwrap();
    let ct = store.lookup("http://example.org/ct").unwrap().unwrap();
    let root = build_entity_text(&store, ct).unwrap();
    assert!(root.contains("koror"));
    assert!(!root.contains("named-"));
    let named = build_entity_text_in_graph(&store, ct, graph).unwrap();
    assert!(named.contains("named-host"));
    assert!(named.contains("type: named-type"));
    assert!(!named.contains("koror"));
    assert!(!named.contains("automation"));
}
