//! Scoped scans cost the scope, not the store, and rank exactly as before.
use std::collections::HashSet;

use serde_json::json;

use super::ROWS_SCORED;
use crate::Store;
use crate::vector::{KnowledgeVectorStore, VectorMatch};

const DIM: usize = 8;

fn vector(seed: usize) -> Vec<f32> {
    (0..DIM)
        .map(|i| ((seed * 7 + i) as f32 * 0.37).sin())
        .collect()
}

fn scored<T>(run: impl FnOnce() -> T) -> (T, usize) {
    ROWS_SCORED.with(|c| c.set(0));
    let out = run();
    (out, ROWS_SCORED.with(std::cell::Cell::get))
}

fn ids(matches: &[VectorMatch]) -> Vec<(i64, u64)> {
    matches
        .iter()
        .map(|m| (m.entity_id, m.score.to_bits()))
        .collect()
}

/// A store of `total` embedded entities; `seed % 5` repeats, so many rows tie.
fn store(total: usize) -> (Store, Vec<i64>) {
    let store = Store::open_in_memory().unwrap();
    let mut all = Vec::new();
    for n in 0..total {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .embed_entity(id, &format!("e{n}"), &vector(n % 5), "2026-01-01")
            .unwrap();
        all.push(id);
    }
    (store, all)
}

#[test]
fn member_scan_cost_follows_scope_size_not_store_size() {
    let (store, all) = store(2000);
    // Members inserted in descending order, plus a second current row for one
    // of them: neither may change the ranking or its tie-breaks.
    let members: HashSet<i64> = all.iter().rev().step_by(100).copied().collect();
    let extra = *all.iter().rev().nth(100).unwrap();
    store
        .embed_entity(extra, "again", &vector(3), "2026-02-01")
        .unwrap();
    let query = vector(2);
    let (before, full) = scored(|| {
        store
            .vector_search_where(&query, 7, None, &mut |id| Ok(members.contains(&id)))
            .unwrap()
    });
    let (after, scoped) = scored(|| {
        store
            .vector_search_among(&query, 7, None, &members, &mut |_| Ok(true))
            .unwrap()
    });
    assert_eq!(ids(&after), ids(&before), "ranking oracle changed");
    assert!(full > 2000, "positive control scans the store: {full}");
    assert_eq!(
        scoped,
        members.len() + 1,
        "scoped scan read outside the scope"
    );
}

#[test]
fn tiny_member_scans_do_not_count_the_entire_vector_index() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (store, all) = store(2000);
    let members: HashSet<_> = all.iter().take(3).copied().collect();
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    store
        .conn
        .progress_handler(
            100,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let result = store
        .vector_search_among(&vector(2), 10, None, &members, &mut |_| Ok(true))
        .unwrap();
    let callbacks = steps.swap(0, Ordering::Relaxed);
    let count: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vectors WHERE valid_to IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let full_count = steps.load(Ordering::Relaxed);
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    assert_eq!(result.len(), 3);
    assert_eq!(count, 2000);
    assert!(
        full_count > callbacks * 2,
        "positive control must walk the current index"
    );
    println!("tiny-member 100-step callbacks={callbacks}");
    assert!(
        callbacks < 20,
        "counted the entire vector index: {callbacks}"
    );
}

#[test]
fn member_scan_still_applies_keep_and_falls_back_for_a_large_scope() {
    let (store, all) = store(40);
    let members: HashSet<i64> = all.iter().copied().collect();
    let query = vector(1);
    let odd = |id: i64| id % 2 == 1;
    let want = store
        .vector_search_where(&query, 5, None, &mut |id| Ok(odd(id)))
        .unwrap();
    let (got, rows) = scored(|| {
        store
            .vector_search_among(&query, 5, None, &members, &mut |id| Ok(odd(id)))
            .unwrap()
    });
    assert_eq!(ids(&got), ids(&want));
    assert!(got.iter().all(|m| odd(m.entity_id)));
    assert_eq!(rows, 40, "a whole-store scope is one sequential scan");
}

/// A plane reads its own rows until the request has a ranking of every vector,
/// then walks that ranking. Both give the full scan's answer.
#[test]
fn members_walk_a_finished_ranking_instead_of_reading_their_rows() {
    use crate::snapshot_pin::SnapshotPin;
    use crate::vector::shared_ranking::Rankings;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("members.db");
    let path = path.to_str().unwrap();
    let mut all = Vec::new();
    let writer = Store::open(path).unwrap();
    for n in 0..200 {
        let id = writer.intern(&format!("urn:member:{n}")).unwrap();
        // Ties: only every fifth vector is distinct.
        writer
            .embed_entity(id, "m", &vector(n % 5), "2026-01-01")
            .unwrap();
        all.push(id);
    }
    writer.ensure_compact_vectors().unwrap();
    let members: HashSet<i64> = all.iter().step_by(9).copied().collect();
    let query = vector(2);
    for compact in [false, true] {
        let mut reader = Store::open_read_only(path).unwrap();
        reader.search_config_mut().compact_vectors = compact;
        let rankings = Rankings::new(SnapshotPin::start(path).unwrap());
        let version = rankings.version().unwrap();
        let _snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.vector_count().unwrap();
        let search = || {
            scored(|| {
                reader
                    .vector_search_among(&query, 12, None, &members, &mut |id| Ok(id % 2 == 0))
                    .unwrap()
            })
        };
        let want = reader
            .vector_search_where(&query, 12, None, &mut |id| {
                Ok(members.contains(&id) && id % 2 == 0)
            })
            .unwrap();
        let _attached = rankings.attach(&reader, version).unwrap();
        let (own, rows) = search();
        assert_eq!((ids(&own), rows), (ids(&want), members.len()));
        reader.vector_ranking(&query, None).unwrap();
        let (walked, rows) = search();
        assert_eq!((ids(&walked), rows), (ids(&want), 0));
    }
}

#[test]
fn owner_planning_uses_the_current_index_even_without_statistics() {
    let (store, _) = store(40);
    let sql = store.current_owner_sql().unwrap();
    let plan: String = store
        .conn
        .query_row(&format!("EXPLAIN QUERY PLAN {sql}"), [], |row| row.get(3))
        .unwrap();
    assert!(plan.contains("idx_vectors_current"), "{plan}");

    // A legacy database opened without migrations still has a usable plan.
    store
        .conn
        .execute_batch("DROP INDEX idx_vectors_current")
        .unwrap();
    let mut stmt = store
        .conn
        .prepare(store.current_owner_sql().unwrap())
        .unwrap();
    let owners = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<HashSet<_>>>()
        .unwrap();
    assert_eq!(owners.len(), 40);
}

#[test]
fn unembedded_members_do_not_force_a_whole_store_scan() {
    let (store, all) = store(2000);
    let mut members: HashSet<i64> = all.iter().take(3).copied().collect();
    for n in 0..3000 {
        members.insert(store.intern(&format!("urn:unembedded:{n}")).unwrap());
    }
    let query = vector(2);
    let before = store
        .vector_search_where(&query, 10, None, &mut |id| Ok(members.contains(&id)))
        .unwrap();
    let (after, cost) = scored(|| {
        store
            .vector_search_among(&query, 10, None, &members, &mut |_| Ok(true))
            .unwrap()
    });
    assert_eq!(ids(&after), ids(&before));
    assert_eq!(
        cost, 3,
        "unembedded subjects must not inflate vector scan cost"
    );
}

#[test]
fn compact_sparse_members_preserve_full_scan_ties() {
    let mut store = Store::open_in_memory().unwrap();
    let all: Vec<_> = (0..40)
        .map(|n| store.intern(&format!("urn:tie:{n}")).unwrap())
        .collect();
    let query = vector(2);
    for id in all.iter().rev() {
        store
            .embed_entity(*id, "tied", &query, "2026-01-01")
            .unwrap();
    }
    let mut members: HashSet<_> = all.iter().take(3).copied().collect();
    for n in 0..100 {
        members.insert(store.intern(&format!("urn:unembedded:{n}")).unwrap());
    }
    store.ensure_compact_vectors().unwrap();
    store.search_config_mut().compact_vectors = true;
    let before = store
        .vector_search_where(&query, 10, None, &mut |id| Ok(members.contains(&id)))
        .unwrap();
    let after = store
        .vector_search_among(&query, 10, None, &members, &mut |_| Ok(true))
        .unwrap();
    assert_eq!(ids(&after), ids(&before));
}

#[test]
fn graph_scoped_semantic_search_scans_only_the_plane() {
    let (mut store, _) = store(3000);
    store.search_config_mut().named_graphs = true;
    let graph = store.graph_create("urn:graph:plane").unwrap();
    let turtle = (0..3)
        .map(|n| {
            format!("<urn:plane:{n}> <http://www.w3.org/2000/01/rdf-schema#label> \"plane {n}\" .")
        })
        .collect::<Vec<_>>()
        .join("\n");
    crate::rdf::ingest_rdf_to_graph(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
        graph,
    )
    .unwrap();
    for n in 0..3 {
        let id = store.intern(&format!("urn:plane:{n}")).unwrap();
        store
            .embed_entity(id, &format!("plane {n}"), &vector(n), "2026-01-01")
            .unwrap();
    }
    let request = json!({
        "mode": "semantic", "embedding": vector(1), "limit": 3,
        "graph": "urn:graph:plane", "verbose": true,
    });
    let (response, rows) = scored(|| crate::tool_search(&store, &request).unwrap());
    let found: HashSet<_> = response["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["entity"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(found, (0..3).map(|n| format!("urn:plane:{n}")).collect());
    assert_eq!(response["results"][0]["entity"], "urn:plane:1");
    assert!(rows <= 3, "a 3-entity plane scored {rows} of 3003 vectors");
}

/// `cargo test --release -p quipu-ai --lib member_scan_timing -- --ignored --nocapture`
#[test]
#[ignore = "timing probe, not an assertion"]
fn member_scan_timing() {
    let store = Store::open_in_memory().unwrap();
    let dim = 384;
    let embed = |n: usize| -> Vec<f32> {
        (0..dim)
            .map(|i| ((n * 31 + i) as f32 * 0.013).sin())
            .collect()
    };
    let mut all = Vec::new();
    for n in 0..60_000 {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .embed_entity(id, "t", &embed(n), "2026-01-01")
            .unwrap();
        all.push(id);
    }
    let query = embed(7);
    for plane in [600, 6_000, 25_000] {
        let members: HashSet<i64> = all.iter().step_by(60_000 / plane).copied().collect();
        let t = std::time::Instant::now();
        let (_, full) = scored(|| {
            store
                .vector_search_where(&query, 30, None, &mut |id| Ok(members.contains(&id)))
                .unwrap()
        });
        let before = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        let (_, scoped) = scored(|| {
            store
                .vector_search_among(&query, 30, None, &members, &mut |_| Ok(true))
                .unwrap()
        });
        let after = t.elapsed().as_millis();
        println!(
            "plane={plane} of 60000: before {before}ms/{full} rows, after {after}ms/{scoped} rows"
        );
    }
}
