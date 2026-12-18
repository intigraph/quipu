//! Reader and writer phases of a GitHub delivery batch, profiled as `/episode`
//! runs them: preparation on a reader with the request clock visible to the
//! reader sub-phases, then the commit under a writer window.
//!
//! Every delivery carries one new activity and one subject that already exists
//! by exact IRI, which is the shape the GitHub producer sends: the pull request,
//! issue or run an event is about was written by an earlier delivery.
use super::{GRAPH, NS, fixture, phase_values, reused_subject_episode};
use crate::episode_profile::{Phase, Request};
use crate::{EmbeddingProvider, Store};
use std::{sync::Arc, time::Instant};

const DIMS: usize = 384;

/// A deterministic stand-in for the ONNX model: equal text, equal vector.
struct HashEmbedder;

impl EmbeddingProvider for HashEmbedder {
    fn embed_text(&self, text: &str) -> crate::Result<Vec<f32>> {
        let mut state = 0xcbf2_9ce4_8422_2325u64;
        for byte in text.bytes() {
            state = (state ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Ok((0..DIMS)
            .map(|d| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407 + d as u64);
                ((state >> 33) as f32 / u32::MAX as f32) - 0.25
            })
            .collect())
    }

    fn dimension(&self) -> usize {
        DIMS
    }
}

/// `vectors` current embeddings for the fixture's history entities.
fn embed_history(store: &Store, vectors: usize) {
    store.conn.execute_batch("BEGIN").unwrap();
    for i in 0..vectors {
        let text = format!("history-{i}");
        let id = store.intern(&format!("{NS}{text}")).unwrap();
        let embedding = HashEmbedder.embed_text(&text).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from) VALUES(?1,?2,?3,'2026-01-01')",
                rusqlite::params![id, text, crate::vector::f32_slice_to_bytes(&embedding)],
            )
            .unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
}

/// One delivery as `/episode` runs it, its phases charged to `client`.
fn deliver(store: &mut Store, client: &str, payload: &serde_json::Value) -> serde_json::Value {
    let started = Instant::now();
    let request = Request::new(started);
    request.enter(Phase::ReaderPreparation);
    let prepared = crate::episode_profile::preparing(Some(request.clone()), || {
        crate::tool_episode_prepare(store, payload)
            .unwrap()
            .unwrap()
    });
    let result = request.writer(|| {
        let _writer = crate::episode_profile::writer_window();
        crate::tool_episode_commit(store, prepared).unwrap()
    });
    if let Some(work) = store.take_deferred_embed() {
        request.enter(Phase::DeferredEmbedding);
        let embeddings = HashEmbedder.embed_batch(&work.texts()).unwrap();
        store.apply_deferred_embed(&work, &embeddings).unwrap();
    }
    request.finish(crate::metrics::metrics(), client, started);
    result
}

/// The production-shaped profile behind the reused-subject resolution skip.
/// `EPISODE_SCALE_SIZE` facts, `EPISODE_SCALE_VECTORS` embeddings and
/// `EPISODE_SCALE_SAMPLES` deliveries; the first delivery warms caches and is
/// not counted.
#[test]
#[ignore = "explicit offline GitHub batch profile"]
fn github_batch_reader_profile() {
    let env = |name: &str, default: usize| {
        std::env::var(name).map_or(default, |v| v.parse::<usize>().unwrap())
    };
    let size = env("EPISODE_SCALE_SIZE", 300_000);
    let vectors = env("EPISODE_SCALE_VECTORS", 100_000);
    let samples = env("EPISODE_SCALE_SAMPLES", 50);
    let (_dir, mut store) = fixture(size);
    embed_history(&store, vectors);
    store.set_embedding_provider(Arc::new(HashEmbedder));
    store.resolution_config_mut().enabled = true;
    store.resolution_config_mut().cache_labels = true;
    store.prepare_resolution_index().unwrap();
    let client = "github-reader-profile";
    deliver(&mut store, client, &reused_subject_episode(0));
    let before = phase_values(client, "sum");
    let started = Instant::now();
    for n in 1..=samples {
        let result = deliver(&mut store, client, &reused_subject_episode(n));
        assert_eq!(result["outcome"], "created");
        // The run lives in the delivery's own graph, so it is reused unsearched.
        let shared = result["resolution_hints"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["node"] == "github.WFR_shared")
            .expect("the shared run carries a hint");
        assert_eq!(shared["candidates"][0]["matched_on"], "exact_iri");
    }
    let total = started.elapsed().as_secs_f64();
    for ((phase, after), before) in Phase::ALL
        .iter()
        .zip(phase_values(client, "sum"))
        .zip(before)
    {
        println!(
            "github_reader_batch phase={} seconds={:.6}",
            phase.name(),
            after - before
        );
    }
    println!(
        "github_reader_batch size={size} vectors={vectors} records={samples} total_s={total:.6}"
    );
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let shared = store
        .lookup(&format!("{NS}github.WFR_shared"))
        .unwrap()
        .unwrap();
    assert!(store.entity_in_graph(shared, graph).unwrap());
}
