//! Breadth picks the cheaper membership check and never changes the answer.
use serde_json::json;

use super::{BREADTH_SAMPLES, FORCE_LAZY};
use crate::search_graph_scope::GraphScope;
use crate::{Store, schema::ROOT_GRAPH_IRI};

const AT: &str = "2026-01-01T00:00:00Z";

fn vector(seed: usize) -> Vec<f32> {
    (0..8)
        .map(|i| ((seed * 7 + i) as f32 * 0.37).sin())
        .collect()
}

/// ROOT holds `root` entities, `urn:graph:wide` holds `wide` and
/// `urn:graph:thin` holds `thin`; every entity has one current vector, and
/// `seed % 5` repeats so many scores tie.
fn store(root: usize, wide: usize, thin: usize) -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.search_config_mut().named_graphs = true;
    let mut seed = 0;
    for (graph, count) in [
        (None, root),
        (Some("urn:graph:wide"), wide),
        (Some("urn:graph:thin"), thin),
    ] {
        let tag = graph.map_or("root", |g| g.rsplit(':').next().unwrap());
        let text: String = (0..count)
            .map(|n| {
                format!(
                    "<urn:{tag}:{n}> <http://www.w3.org/2000/01/rdf-schema#label> \"{tag} {n}\" .\n"
                )
            })
            .collect();
        let format = oxrdfio::RdfFormat::Turtle;
        if let Some(graph) = graph {
            let id = s.graph_create(graph).unwrap();
            crate::rdf::ingest_rdf_to_graph(
                &mut s,
                text.as_bytes(),
                format,
                None,
                AT,
                None,
                None,
                id,
            )
            .unwrap();
        } else {
            crate::rdf::ingest_rdf(&mut s, text.as_bytes(), format, None, AT, None, None).unwrap();
        }
        for n in 0..count {
            let id = s.intern(&format!("urn:{tag}:{n}")).unwrap();
            s.vector_store()
                .embed_entity(id, &format!("{tag} {n}"), &vector(seed % 5), AT)
                .unwrap();
            seed += 1;
        }
    }
    s
}

fn scope(s: &Store, graphs: &[&str]) -> GraphScope {
    GraphScope::parse(s, &json!({ "graphs": graphs })).unwrap()
}

#[test]
fn breadth_follows_the_scope_share_of_current_vectors() {
    let s = store(60, 300, 4);
    assert!(scope(&s, &["urn:graph:wide"]).is_broad(&s, None).unwrap());
    assert!(!scope(&s, &["urn:graph:thin"]).is_broad(&s, None).unwrap());
    // ROOT is 60 of 364 vectors: narrow, so a small ROOT keeps its member set.
    assert!(!scope(&s, &[ROOT_GRAPH_IRI]).is_broad(&s, None).unwrap());
    // A union is judged as a whole.
    assert!(
        scope(&s, &[ROOT_GRAPH_IRI, "urn:graph:thin"])
            .is_broad(&s, None)
            .map(|b| !b)
            .unwrap()
    );
    assert!(
        scope(&s, &["urn:graph:thin", "urn:graph:wide"])
            .is_broad(&s, None)
            .unwrap()
    );
}

#[test]
fn an_empty_vector_table_is_never_broad() {
    let s = store(0, 0, 0);
    assert!(!scope(&s, &[ROOT_GRAPH_IRI]).is_broad(&s, None).unwrap());
}

/// VM steps spent by `is_broad` and by `entities` for one wide-graph scope.
fn costs(wide: usize) -> (usize, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let s = store(10, wide, 3);
    let steps = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    s.conn
        .progress_handler(
            1,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let wide_scope = scope(&s, &["urn:graph:wide"]);
    assert!(wide_scope.is_broad(&s, None).unwrap());
    let sampled = steps.swap(0, Ordering::Relaxed);
    wide_scope.entities(&s, None).unwrap();
    let materialized = steps.load(Ordering::Relaxed);
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    (sampled, materialized)
}

#[test]
fn the_estimate_cost_is_flat_while_member_reads_grow_with_the_graph() {
    let (small_sample, small_members) = costs(1000);
    let (large_sample, large_members) = costs(4000);
    println!(
        "vm steps ({BREADTH_SAMPLES} samples): 1000 members sample={small_sample} \
         materialize={small_members}; 4000 members sample={large_sample} \
         materialize={large_members}"
    );
    assert!(
        large_members > small_members * 3,
        "positive control: reading members must grow with the graph"
    );
    assert!(
        large_sample * 2 < small_sample * 3,
        "the estimate must not grow with the graph: {small_sample} -> {large_sample}"
    );
}

#[test]
fn broad_and_narrow_paths_return_identical_rankings() {
    let s = store(40, 300, 4);
    for graphs in [
        vec!["urn:graph:wide"],
        vec![ROOT_GRAPH_IRI, "urn:graph:wide"],
        vec!["urn:graph:thin", "urn:graph:wide"],
        vec!["urn:graph:thin"],
    ] {
        for valid_at in [None, Some("2026-06-01T00:00:00Z")] {
            let mut input = json!({
                "embedding": vector(2), "graphs": graphs, "limit": 7, "verbose": true
            });
            if let Some(at) = valid_at {
                input["valid_at"] = json!(at);
            }
            let chosen = crate::tool_search(&s, &input).unwrap();
            FORCE_LAZY.with(|f| f.set(true));
            let lazy = crate::tool_search(&s, &input);
            FORCE_LAZY.with(|f| f.set(false));
            let lazy = lazy.unwrap();
            assert!(chosen["count"].as_u64().unwrap() > 0, "{graphs:?}");
            assert_eq!(
                chosen["results"], lazy["results"],
                "{graphs:?} at {valid_at:?}"
            );
        }
    }
}

#[test]
fn many_unembedded_members_keep_the_member_set() {
    // 4 embedded subjects own a tiny share of 364 vectors. 200 unembedded
    // subjects give the plane more members than a quarter of the vectors, but
    // a per-candidate walk would meet mostly non-members, so the plane keeps
    // its member set.
    let mut s = store(60, 300, 4);
    let thin = s.registered_graph_id("urn:graph:thin").unwrap().unwrap();
    let text: String = (0..200)
        .map(|n| {
            format!("<urn:bare:{n}> <http://www.w3.org/2000/01/rdf-schema#label> \"bare {n}\" .\n")
        })
        .collect();
    crate::rdf::ingest_rdf_to_graph(
        &mut s,
        text.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        thin,
    )
    .unwrap();
    let plane = scope(&s, &["urn:graph:thin"]);
    assert!(!plane.is_broad(&s, None).unwrap());
    let members = plane.member_set(&s, None).unwrap().unwrap();
    assert_eq!(members, plane.entities(&s, None).unwrap());
    assert_eq!(members.len(), 204);
    // SQLite also filters broad scopes before computing any dots.
    assert!(
        scope(&s, &["urn:graph:wide"])
            .member_set(&s, None)
            .unwrap()
            .is_some()
    );
    let input =
        json!({"embedding": vector(2), "graph": "urn:graph:thin", "limit": 7, "verbose": true});
    assert_eq!(crate::tool_search(&s, &input).unwrap()["count"], 4);
}
