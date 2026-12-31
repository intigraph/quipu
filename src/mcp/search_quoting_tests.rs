//! Search inputs and stored IRIs keep their quotes and line breaks.
use super::*;

const GROUP: &str = "rig 'a' \"b\"\r\nc\\";

fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    crate::rdf::ingest_rdf(
        &mut store,
        br#"<http://example.org/o'brien> <http://www.w3.org/2000/01/rdf-schema#label> "O'Brien" ;
              a <http://example.org/Person> ;
              <http://www.w3.org/ns/prov#wasGeneratedBy> <http://example.org/episode> .
            <http://example.org/episode> <http://aegis.gastown.local/ontology/groupId>
              "rig 'a' \"b\"\r\nc\\" ."#
            .as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let id = store.lookup("http://example.org/o'brien").unwrap().unwrap();
    store
        .embed_entity(id, "O'Brien", &[1.0, 0.0], "2026-01-01T00:00:00Z")
        .unwrap();
    store
}

#[test]
fn an_iri_with_an_apostrophe_is_found_with_its_provenance() {
    let store = store();
    let nodes = crate::tool_search_nodes(&store, &serde_json::json!({"query": "o'brien"})).unwrap();
    assert_eq!(nodes["count"], 1, "{nodes}");
    assert_eq!(nodes["nodes"][0]["label"], "O'Brien", "{nodes}");
    let facts = crate::tool_search_facts(&store, &serde_json::json!({"query": "O'Brien"})).unwrap();
    assert!(
        facts["facts"][0]["provenance"]["episode"].is_string(),
        "{facts}"
    );
}

#[test]
fn a_group_id_matches_literally_whatever_it_contains() {
    let store = store();
    for (group, hits) in [
        (GROUP, 1),
        ("rig 'a' \"b\"\nc\\", 0),
        ("x' || true || '", 0),
    ] {
        let input = serde_json::json!({"query": "brien", "group_ids": [group]});
        let nodes = crate::tool_search_nodes(&store, &input).unwrap();
        assert_eq!(nodes["count"], hits, "{group:?}: {nodes}");
        let facts = crate::tool_search_facts(&store, &input).unwrap();
        assert_eq!(facts["count"], hits, "{group:?}: {facts}");
        let input = serde_json::json!({"embedding": [1.0, 0.0], "group_ids": [group]});
        let found = crate::tool_search(&store, &input).unwrap();
        assert_eq!(
            found["results"].as_array().unwrap().len(),
            hits,
            "{group:?}: {found}"
        );
    }
}

/// A type filter stands in `<…>`; one that tries to leave it is refused.
#[test]
fn a_type_filter_cannot_leave_its_iri() {
    let store = store();
    for (entity_type, hits) in [
        ("http://example.org/Person", Some(1)),
        ("http://example.org/None> . } #", None),
        ("http://example.org/None>.?s?p?o.?s?p<http://x", None),
    ] {
        let input = serde_json::json!({"query": "brien", "entity_type_filter": entity_type});
        let nodes = crate::tool_search_nodes(&store, &input);
        assert_eq!(
            nodes.ok().map(|n| n["count"].as_u64().unwrap()),
            hits,
            "{entity_type}"
        );
    }
}
