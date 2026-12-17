//! A node already present by exact IRI against a node that is new.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::*;
use crate::embedding::EmbeddingProvider;
use crate::episode::{IngestResolutionOpts, Node};

const BASE: &str = "http://example.org/";

/// Counts embeddings, so a test can tell a searched node from a skipped one.
struct Counting(Arc<AtomicUsize>);

impl EmbeddingProvider for Counting {
    fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let seed = text.len() as f32;
        Ok((0..8).map(|i| (seed + i as f32 * 0.1).sin()).collect())
    }

    fn dimension(&self) -> usize {
        8
    }
}

/// Alice and Alicia exist; `Thing` exists only as the object of a fact.
fn store() -> (Store, Arc<AtomicUsize>) {
    let mut store = Store::open_in_memory().unwrap();
    let embeds = Arc::new(AtomicUsize::new(0));
    store.set_embedding_provider(Arc::new(Counting(Arc::clone(&embeds))));
    store.embedding_config_mut().auto_embed = true;
    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .
ex:Alice a ex:Person ; rdfs:label "Alice" ; rdfs:seeAlso ex:Thing .
ex:Alicia a ex:Person ; rdfs:label "Alicia" .
"#;
    crate::rdf::ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    embeds.store(0, Ordering::SeqCst);
    (store, embeds)
}

fn query<'a>(name: &'a str, iri: &str) -> NodeQuery<'a> {
    NodeQuery {
        name,
        iri: iri.to_owned(),
        properties: vec![],
        declared_distinct: &[],
    }
}

fn shown(candidates: &[EntityCandidate]) -> Vec<(String, u64, String)> {
    candidates
        .iter()
        .map(|c| (c.iri.clone(), c.score.to_bits(), c.matched_on.clone()))
        .collect()
}

#[test]
fn a_reused_node_names_itself_and_is_not_searched() {
    let (store, embeds) = store();
    let alice = format!("{BASE}Alice");
    let result = resolve_nodes(&store, &[query("Alice", &alice)], 0.85, 3, true).unwrap();
    assert_eq!(
        embeds.load(Ordering::SeqCst),
        0,
        "no embedding for a reused node"
    );
    assert_eq!(result.reused, vec![alice.clone()]);
    assert_eq!(
        shown(&result.hints[0].1),
        vec![(alice, 1f64.to_bits(), "exact_iri".to_owned())],
        "Alicia is not reported against the entity Alice already is"
    );
    assert!(
        result.refusal.is_none(),
        "writing an existing IRI mints nothing"
    );
    assert!(result.contentions.is_empty());
}

#[test]
fn a_new_node_beside_a_reused_one_resolves_as_it_does_alone() {
    let (store, embeds) = store();
    let alone = resolve_nodes(
        &store,
        &[query("Alicia", &format!("{BASE}new/Alicia"))],
        0.85,
        3,
        false,
    )
    .unwrap();
    assert_eq!(embeds.swap(0, Ordering::SeqCst), 1);
    let mixed = resolve_nodes(
        &store,
        &[
            query("Alice", &format!("{BASE}Alice")),
            query("Alicia", &format!("{BASE}new/Alicia")),
        ],
        0.85,
        3,
        false,
    )
    .unwrap();
    assert_eq!(
        embeds.load(Ordering::SeqCst),
        1,
        "only the new node is embedded"
    );
    let new = mixed.hints.iter().find(|(n, _)| n == "Alicia").unwrap();
    assert_eq!(shown(&new.1), shown(&alone.hints[0].1));
    assert!(alone.reused.is_empty());
    // The new node's top claim is Alicia; the reused node claims only itself.
    assert!(mixed.contentions.is_empty(), "{:?}", mixed.contentions);
}

#[test]
fn an_iri_that_is_only_an_object_is_still_searched() {
    let (store, embeds) = store();
    let result = resolve_nodes(
        &store,
        &[query("Thing", &format!("{BASE}Thing"))],
        0.85,
        3,
        false,
    )
    .unwrap();
    assert!(result.reused.is_empty());
    assert_eq!(embeds.load(Ordering::SeqCst), 1);
}

#[test]
fn a_new_node_claiming_a_reused_one_still_contends_with_it() {
    let (store, _) = store();
    let result = resolve_nodes(
        &store,
        &[
            query("Alice", &format!("{BASE}Alice")),
            query("Alice", &format!("{BASE}new/Alice")),
        ],
        0.85,
        3,
        false,
    )
    .unwrap();
    assert_eq!(result.contentions.len(), 1, "{:?}", result.contentions);
    assert_eq!(result.contentions[0].iri, format!("{BASE}Alice"));
}

fn node(name: &str) -> Node {
    Node {
        name: name.into(),
        iri: None,
        node_type: None,
        description: None,
        properties: None,
        distinct_from: vec![],
    }
}

#[test]
fn revalidation_resolves_again_when_a_reused_subject_was_retracted() {
    let (mut store, _) = store();
    let opts = IngestResolutionOpts {
        enabled: true,
        threshold: 0.85,
        top_k: 3,
        strict_mode: false,
    };
    let nodes = [node("Alice")];
    let read_at = ResolutionGeneration::of(&store).unwrap();
    let resolved = resolve_episode_nodes(&store, &nodes, None, BASE, &opts).unwrap();
    assert_eq!(resolved.reused, vec![format!("{BASE}Alice")]);
    // Another write commits in between, leaving Alice in place.
    crate::rdf::ingest_rdf(
        &mut store,
        &b"<http://example.org/Other> <http://www.w3.org/2000/01/rdf-schema#label> \"Other\" ."[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-01-02",
        None,
        None,
    )
    .unwrap();
    let kept = revalidate_episode_resolution(&store, &nodes, BASE, &opts, &read_at, resolved)
        .unwrap()
        .expect("the subject is still present");
    assert_eq!(kept.hints[0].1[0].matched_on, "exact_iri");
    // Now Alice is retracted between the phases: never searched, so resolve in full.
    let read_at = ResolutionGeneration::of(&store).unwrap();
    let resolved = resolve_episode_nodes(&store, &nodes, None, BASE, &opts).unwrap();
    let alice = store.lookup(&format!("{BASE}Alice")).unwrap().unwrap();
    store
        .retract_entity(alice, None, "2026-01-03", None)
        .unwrap();
    assert!(
        revalidate_episode_resolution(&store, &nodes, BASE, &opts, &read_at, resolved)
            .unwrap()
            .is_none()
    );
}
