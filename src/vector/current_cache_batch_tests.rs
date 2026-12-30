//! The batched search over the shared copy ranks exactly like the batched
//! `SQLite` scan, and an episode's resolution comes out identical either way.
use std::sync::Arc;
use std::time::Instant;

use super::super::BUILDS;
use crate::Store;
use crate::embedding::EmbeddingProvider;
use crate::vector::{KnowledgeVectorStore, VectorMatch, f32_slice_to_bytes};

const DIM: usize = 12;

fn vector(seed: usize, dims: usize) -> Vec<f32> {
    (0..dims)
        .map(|i| ((seed * 7 + i) as f32 * 0.37).sin())
        .collect()
}

/// `total` embedded entities; `seed % 5` repeats, so many scores tie.
fn store(total: usize) -> (Store, Vec<i64>) {
    let store = Store::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for n in 0..total {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .embed_entity(id, &format!("e{n}"), &vector(n % 5, DIM), "2026-01-01")
            .unwrap();
        ids.push(id);
    }
    (store, ids)
}

type Fingerprint = Vec<Vec<(i64, u64, String)>>;

fn fingerprint(results: Vec<Vec<VectorMatch>>) -> Fingerprint {
    results
        .into_iter()
        .map(|rows| {
            rows.into_iter()
                .map(|r| (r.entity_id, r.score.to_bits(), r.text))
                .collect()
        })
        .collect()
}

fn batch(store: &mut Store, copy: bool, queries: &[Vec<f32>], limit: usize) -> Fingerprint {
    store.search_config_mut().shared_vector_copy = copy;
    let queries: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    fingerprint(store.vector_search_batch(&queries, limit, None).unwrap())
}

fn queries() -> Vec<Vec<f32>> {
    let mut queries: Vec<Vec<f32>> = (0..7).map(|s| vector(s, DIM)).collect();
    queries.push(vec![0.0; DIM]);
    queries
}

#[test]
fn batch_over_the_copy_is_bit_identical_to_the_sqlite_batch_and_single_searches() {
    // 203 rows: not a multiple of the 8-row block, so the tail path runs too.
    let (mut store, ids) = store(203);
    for update in [false, true] {
        if update {
            store.close_embedding(ids[0], "2026-02-01").unwrap();
            store.close_embedding(ids[9], "2026-02-01").unwrap();
            store
                .embed_entity(ids[3], "new", &vector(4, DIM), "2026-03-01")
                .unwrap();
        }
        for limit in [0, 1, 5, 30, 203, 400] {
            let scanned = batch(&mut store, false, &queries(), limit);
            let copied = batch(&mut store, true, &queries(), limit);
            assert_eq!(copied, scanned, "limit {limit}, update {update}");
            store.search_config_mut().shared_vector_copy = false;
            let single: Fingerprint = queries()
                .iter()
                .map(|q| fingerprint(vec![store.vector_search(q, limit, None).unwrap()]).remove(0))
                .collect();
            assert_eq!(copied, single, "each result equals its own search");
        }
    }
}

#[test]
fn batch_uses_the_copy_and_reuses_it_unchanged() {
    let (store, _) = store(40);
    let owned = queries();
    let refs: Vec<&[f32]> = owned.iter().map(Vec::as_slice).collect();
    BUILDS.with(|c| c.set(0));
    assert!(store.cached_current_tops(&refs, 5, None).unwrap().is_some());
    assert_eq!(BUILDS.with(std::cell::Cell::get), 1);
    BUILDS.with(|c| c.set(0));
    let again = store.cached_current_tops(&refs, 5, None).unwrap().unwrap();
    assert_eq!(
        BUILDS.with(std::cell::Cell::get),
        0,
        "no rebuild, no rescan"
    );
    assert_eq!(again.len(), refs.len());
}

#[test]
fn disabled_copy_or_empty_batch_scans_nothing_from_memory() {
    let (mut store, _) = store(10);
    store.search_config_mut().shared_vector_copy = false;
    let query = vector(1, DIM);
    assert!(
        store
            .cached_current_tops(&[&query], 3, None)
            .unwrap()
            .is_none()
    );
    store.search_config_mut().shared_vector_copy = true;
    assert!(store.vector_search_batch(&[], 3, None).unwrap().is_empty());
}

#[test]
fn dimension_mismatch_fails_on_both_paths() {
    let (mut store, _) = store(10);
    let wrong = [vec![1.0f32; DIM + 1]];
    for copy in [false, true] {
        store.search_config_mut().shared_vector_copy = copy;
        let refs: Vec<&[f32]> = wrong.iter().map(Vec::as_slice).collect();
        let err = store.vector_search_batch(&refs, 3, None).unwrap_err();
        assert!(
            err.to_string().contains("dimension mismatch"),
            "copy {copy}"
        );
    }
}

#[test]
fn a_pending_write_sees_its_own_rows_on_both_paths() {
    let (mut store, ids) = store(30);
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .embed_entity(ids[2], "pending", &vector(6, DIM), "2026-04-01")
        .unwrap();
    let scanned = batch(&mut store, false, &queries(), 6);
    let copied = batch(&mut store, true, &queries(), 6);
    assert_eq!(copied, scanned);
    assert_eq!(copied[6][0].0, ids[2], "the uncommitted vector ranks first");
    store.conn.execute_batch("ROLLBACK").unwrap();
    let scanned = batch(&mut store, false, &queries(), 6);
    assert_eq!(batch(&mut store, true, &queries(), 6), scanned);
    assert_ne!(scanned[6][0].0, ids[2], "the rolled-back vector is gone");
}

/// Maps `entity-<n>` to stored entity `n`'s vector, so resolution finds it.
struct IndexProvider(usize);

impl EmbeddingProvider for IndexProvider {
    fn embed_text(&self, text: &str) -> crate::Result<Vec<f32>> {
        let n: usize = text.trim_start_matches("entity-").parse().unwrap_or(0);
        Ok(vector(n, self.0))
    }

    fn dimension(&self) -> usize {
        self.0
    }
}

fn episode_store(rows: usize, dims: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    for n in 0..rows {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from) VALUES(?1,?2,?3,'2026-01-01')",
                rusqlite::params![id, format!("entity-{n}"), f32_slice_to_bytes(&vector(n, dims))],
            )
            .unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
    store.set_embedding_provider(Arc::new(IndexProvider(dims)));
    store
}

/// The resolution an `nodes`-node episode gets, and how long the pass took.
fn resolve_episode(store: &mut Store, copy: bool, nodes: usize, step: usize) -> (String, f64) {
    store.search_config_mut().shared_vector_copy = copy;
    let names: Vec<String> = (0..nodes).map(|k| format!("entity-{}", k * step)).collect();
    let queries: Vec<crate::resolution::NodeQuery<'_>> = names
        .iter()
        .map(|name| crate::resolution::NodeQuery {
            name,
            iri: format!("urn:new:{name}"),
            properties: Vec::new(),
            declared_distinct: &[],
        })
        .collect();
    let start = Instant::now();
    let resolution = crate::resolution::resolve_nodes(store, &queries, 0.9, 3, false).unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    (
        format!("{:?} {:?}", resolution.hints, resolution.contentions),
        elapsed,
    )
}

#[test]
fn episode_resolution_is_identical_with_and_without_the_copy() {
    let mut store = episode_store(300, DIM);
    let (scanned, _) = resolve_episode(&mut store, false, 9, 31);
    let (copied, _) = resolve_episode(&mut store, true, 9, 31);
    assert!(
        scanned.contains("embedding:"),
        "the fixture must match by vector"
    );
    assert_eq!(copied, scanned);
}

/// Before/after timing of an episode's vector matching. `QUIPU_EPISODE_BENCH_ROWS`
/// (default 100k) stored vectors of 384 dimensions; `QUIPU_EPISODE_BENCH_NODES`
/// (default 20) nodes per episode.
#[test]
#[ignore = "explicit offline release timing fixture"]
fn episode_vector_match_before_and_after() {
    let env = |key: &str, default: usize| {
        std::env::var(key)
            .ok()
            .map_or(default, |v| v.parse().unwrap())
    };
    let rows = env("QUIPU_EPISODE_BENCH_ROWS", 100_000);
    let nodes = env("QUIPU_EPISODE_BENCH_NODES", 20);
    let mut store = episode_store(rows, 384);
    let step = rows / nodes.max(1);
    let (expected, _) = resolve_episode(&mut store, false, nodes, step);
    // Build the copy once, as the serving process holds it warm.
    let (warm, cold) = resolve_episode(&mut store, true, nodes, step);
    assert_eq!(warm, expected);
    let mut samples: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
    for round in 0..10 {
        for arm in [round % 2, 1 - round % 2] {
            let (got, seconds) = resolve_episode(&mut store, arm == 1, nodes, step);
            assert_eq!(got, expected, "identical candidates and scores");
            samples[arm].push(seconds * 1000.0);
        }
    }
    for (arm, label) in ["before_sqlite_scan", "after_shared_copy"]
        .iter()
        .enumerate()
    {
        let s = &mut samples[arm];
        s.sort_by(f64::total_cmp);
        println!(
            "arm={label} rows={rows} nodes={nodes} mean_ms={:.1} p50_ms={:.1} max_ms={:.1} parity=identical",
            s.iter().sum::<f64>() / s.len() as f64,
            s[s.len() / 2],
            s[s.len() - 1]
        );
    }
    println!("copy_build_and_first_pass_ms={:.1}", cold * 1000.0);
}
