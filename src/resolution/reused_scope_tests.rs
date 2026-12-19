//! A reused subject is one the write's own dataset holds, not any graph's.
//!
//! The `exact_iri` hint is returned to the writer, so a subject whose facts
//! live only in a graph the write did not select must resolve exactly as a
//! fresh IRI does: no hint naming it, and the full search.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::*;
use crate::embedding::EmbeddingProvider;
use crate::episode::{IngestResolutionOpts, Node};

const BASE: &str = "http://example.org/";
const GRAPH_A: &str = "http://example.org/graph/a";
const GRAPH_B: &str = "http://example.org/graph/b";
const HIDDEN: &str = "http://subjects.example/hidden";
const IN_A: &str = "http://subjects.example/in-a";
const IN_ROOT: &str = "http://subjects.example/in-root";
const FRESH: &str = "http://subjects.example/fresh";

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

fn load(store: &mut Store, turtle: &str, graph: i64) {
    crate::rdf::ingest_rdf_to_graph(
        store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
        graph,
    )
    .unwrap();
}

/// `HIDDEN` holds one unlabeled fact in B only; `IN_A` one in A; `IN_ROOT` one
/// in ROOT. Probe and Probes are labelled in ROOT so a search finds something.
fn store() -> (Store, Arc<AtomicUsize>) {
    let mut store = Store::open_in_memory().unwrap();
    let embeds = Arc::new(AtomicUsize::new(0));
    store.set_embedding_provider(Arc::new(Counting(Arc::clone(&embeds))));
    store.embedding_config_mut().auto_embed = true;
    let a = store.graph_create(GRAPH_A).unwrap();
    let b = store.graph_create(GRAPH_B).unwrap();
    let see_also = "<http://www.w3.org/2000/01/rdf-schema#seeAlso>";
    load(
        &mut store,
        &format!("<{HIDDEN}> {see_also} <http://subjects.example/x> ."),
        b,
    );
    load(
        &mut store,
        &format!("<{IN_A}> {see_also} <http://subjects.example/y> ."),
        a,
    );
    load(
        &mut store,
        &format!(
            "<{IN_ROOT}> {see_also} <http://subjects.example/z> .\n\
             <{BASE}Probe> <http://www.w3.org/2000/01/rdf-schema#label> \"Probe\" .\n\
             <{BASE}Probes> <http://www.w3.org/2000/01/rdf-schema#label> \"Probes\" ."
        ),
        crate::schema::ROOT_GRAPH,
    );
    embeds.store(0, Ordering::SeqCst);
    (store, embeds)
}

fn opts() -> IngestResolutionOpts {
    IngestResolutionOpts {
        enabled: true,
        threshold: 0.85,
        top_k: 3,
        strict_mode: false,
    }
}

fn probe(iri: &str) -> Node {
    Node {
        name: "Probe".into(),
        iri: Some(iri.into()),
        node_type: None,
        description: None,
        properties: None,
        distinct_from: vec![],
    }
}

/// A candidate as (`iri`, score bits, `matched_on`), for exact comparison.
type Shown = (String, u64, String);

fn shown(r: &EpisodeResolution) -> Vec<(String, Vec<Shown>)> {
    r.hints
        .iter()
        .map(|(name, cs)| {
            let cs = cs
                .iter()
                .map(|c| (c.iri.clone(), c.score.to_bits(), c.matched_on.clone()))
                .collect();
            (name.clone(), cs)
        })
        .collect()
}

/// Resolve one Probe node at `iri` into `graph`; return it and the embeddings.
fn resolve(
    store: &Store,
    embeds: &AtomicUsize,
    iri: &str,
    graph: &str,
) -> (EpisodeResolution, usize) {
    embeds.store(0, Ordering::SeqCst);
    let r = resolve_episode_nodes(store, &[probe(iri)], Some(graph), BASE, &opts()).unwrap();
    (r, embeds.load(Ordering::SeqCst))
}

#[test]
fn a_subject_only_in_an_unselected_graph_resolves_like_a_fresh_iri() {
    let (store, embeds) = store();
    let (fresh, fresh_embeds) = resolve(&store, &embeds, FRESH, GRAPH_A);
    let (hidden, hidden_embeds) = resolve(&store, &embeds, HIDDEN, GRAPH_A);
    assert_eq!(fresh_embeds, 1, "a fresh IRI is searched");
    assert_eq!(
        hidden_embeds, fresh_embeds,
        "B-only subject is searched too"
    );
    assert!(hidden.reused.is_empty(), "B is not in A's dataset");
    assert_eq!(shown(&hidden), shown(&fresh), "same hints as a fresh IRI");
    assert!(
        !hidden
            .hints
            .iter()
            .flat_map(|(_, cs)| cs)
            .any(|c| c.matched_on == "exact_iri" || c.iri == HIDDEN),
        "nothing names the hidden subject: {:?}",
        hidden.hints
    );
    assert_eq!(
        hidden.contentions.len(),
        fresh.contentions.len(),
        "no extra claim on the hidden subject"
    );
}

#[test]
fn the_same_subject_is_reused_by_a_write_into_its_own_graph() {
    let (store, embeds) = store();
    let (r, n) = resolve(&store, &embeds, HIDDEN, GRAPH_B);
    assert_eq!(n, 0, "a subject B holds skips embedding for a write into B");
    assert_eq!(r.reused, vec![HIDDEN.to_owned()]);
    assert_eq!(r.hints[0].1[0].matched_on, "exact_iri");
}

#[test]
fn subjects_in_the_destination_or_root_are_reused() {
    let (store, embeds) = store();
    for iri in [IN_A, IN_ROOT] {
        let (r, n) = resolve(&store, &embeds, iri, GRAPH_A);
        assert_eq!(n, 0, "{iri} is visible to A and skips embedding");
        assert_eq!(r.reused, vec![iri.to_owned()]);
    }
    // A ROOT write sees ROOT only: a subject held only by A is fresh there.
    embeds.store(0, Ordering::SeqCst);
    let r = resolve_episode_nodes(&store, &[probe(IN_A)], None, BASE, &opts()).unwrap();
    assert!(r.reused.is_empty());
    assert_eq!(embeds.load(Ordering::SeqCst), 1);
}

#[test]
fn revalidation_keeps_the_write_scope() {
    let (mut store, _) = store();
    let nodes = [probe(IN_A)];
    let read_at = ResolutionGeneration::of(&store).unwrap();
    let resolved = resolve_episode_nodes(&store, &nodes, Some(GRAPH_A), BASE, &opts()).unwrap();
    assert_eq!(resolved.reused, vec![IN_A.to_owned()]);
    // Another write commits in between, so revalidation re-reads presence.
    load(
        &mut store,
        "<http://subjects.example/other> <http://www.w3.org/2000/01/rdf-schema#label> \"Other\" .",
        crate::schema::ROOT_GRAPH,
    );
    let kept = revalidate_episode_resolution(&store, &nodes, BASE, &opts(), &read_at, resolved)
        .unwrap()
        .expect("IN_A is still in A");
    assert_eq!(kept.reused, vec![IN_A.to_owned()]);
    assert_eq!(kept.hints[0].1[0].matched_on, "exact_iri");
}
