//! Disposable-store controls for edge-only episode endpoints.
use super::*;
use serde_json::json;

const GRAPH: &str = "https://example.test/operational/github";
const OTHER: &str = "urn:test:unrelated";
const NOW: &str = "2026-12-02T18:00:00Z";
const BASE: &str = namespace::DEFAULT_BASE_NS;
const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix a: <BASE> .
@prefix q: <http://quipu.dev/ns#> .
a:IssueShape a sh:NodeShape ; sh:targetClass a:GitHubIssue ;
 sh:property [ sh:path a:inGitHubRepository ; sh:class a:GitHubRepository ] .
"#;

fn shapes() -> String {
    SHAPES.replace("<BASE>", &format!("<{BASE}>"))
}

fn seed(store: &mut Store, graph: Option<&str>, class: &str) {
    if let Some(graph) = graph {
        store.graph_create(graph).unwrap();
    }
    crate::tool_knot(
        store,
        &json!({
            "graph": graph,
            "turtle": format!("<{BASE}repo> a <{BASE}{class}> ."),
            "timestamp": NOW
        }),
    )
    .unwrap();
}

fn episode(graph: Option<&str>, inline: bool, name: &str) -> Episode {
    serde_json::from_value(json!({
        "name": name, "graph": graph,
        "nodes": [{"name": "issue", "type": "GitHubIssue"}],
        "edges": [{"source": "issue", "target": "repo", "relation": "inGitHubRepository"}],
        "shapes": inline.then(shapes)
    }))
    .unwrap()
}

fn repository_provenance(store: &Store, graph: i64) -> usize {
    let repo = store.lookup(&format!("{BASE}repo")).unwrap().unwrap();
    let generated = store
        .lookup(&format!("{}wasGeneratedBy", namespace::PROV))
        .unwrap();
    store
        .entity_facts_in_graph(repo, graph)
        .unwrap()
        .iter()
        .filter(|fact| Some(fact.attribute) == generated)
        .count()
}

#[test]
fn edge_only_episode_uses_destination_types_without_repository_provenance() {
    for inline in [false, true] {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        seed(&mut store, Some(GRAPH), "GitHubRepository");
        let graph = store.graph_create(GRAPH).unwrap();
        if !inline {
            store.load_shapes("github", &shapes(), NOW).unwrap();
        }
        assert_eq!(repository_provenance(&store, graph), 0);
        for name in ["delivery-1", "delivery-2"] {
            ingest_episode(&mut store, &episode(Some(GRAPH), inline, name), NOW, BASE).unwrap();
        }
        assert_eq!(repository_provenance(&store, graph), 0);
    }
}

#[test]
fn edge_only_episode_refuses_missing_wrong_and_unrelated_types_atomically() {
    for inline in [false, true] {
        for placement in ["missing", "wrong", "unrelated"] {
            let mut store = Store::open_in_memory_test_ns().unwrap();
            let graph = store.graph_create(GRAPH).unwrap();
            match placement {
                "wrong" => seed(&mut store, Some(GRAPH), "Service"),
                "unrelated" => seed(&mut store, Some(OTHER), "GitHubRepository"),
                _ => {}
            }
            if !inline {
                store.load_shapes("github", &shapes(), NOW).unwrap();
            }
            let result = ingest_episode(
                &mut store,
                &episode(Some(GRAPH), inline, "refused"),
                NOW,
                BASE,
            );
            assert!(
                matches!(result, Err(crate::Error::ValidationFailed { .. })),
                "{placement}: {result:?}"
            );
            for iri in ["issue", "episode_refused"] {
                if let Some(entity) = store.lookup(&format!("{BASE}{iri}")).unwrap() {
                    assert!(
                        store
                            .entity_facts_in_graph(entity, graph)
                            .unwrap()
                            .is_empty()
                    );
                }
            }
        }
    }
}

#[test]
fn edge_only_episode_root_context_is_preserved() {
    for graph in [None, Some(GRAPH)] {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        seed(&mut store, None, "GitHubRepository");
        ingest_episode(&mut store, &episode(graph, true, "root-control"), NOW, BASE).unwrap();
        assert_eq!(repository_provenance(&store, crate::schema::ROOT_GRAPH), 0);
    }
}

#[test]
fn edge_only_episode_emit_uses_destination_context() {
    for exists in [false, true] {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        if exists {
            seed(&mut store, Some(GRAPH), "GitHubRepository");
        }
        let shapes = shapes().replace("sh:targetClass", "q:onViolation \"emit\" ; sh:targetClass");
        store.load_shapes("github", &shapes, NOW).unwrap();
        let ep = episode(Some(GRAPH), false, "emit-control");
        let data = episode_to_turtle(&ep, NOW, BASE, &episode_content_hash(&ep));
        // Named-graph commits deliberately discard advisory events. Observe
        // admission's queue before commit rather than asserting event routing.
        refusals::validate_episode(&store, &ep, &data, NOW).unwrap();
        let violations = store
            .pending_write_events
            .borrow()
            .iter()
            .filter(|event| event.event_type == "shacl.violation")
            .count();
        assert_eq!(violations, usize::from(!exists));
        store.clear_pending_write_events();
        ingest_episode(&mut store, &ep, NOW, BASE).unwrap();
        let violations = store
            .events_after_in(0, 100, None, None, Some(GRAPH))
            .unwrap()
            .into_iter()
            .filter(|event| event.event_type == "shacl.violation")
            .count();
        assert_eq!(violations, 0);
    }
}
