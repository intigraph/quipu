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
    for total in [2, 3000] {
        let (mut store, _) = store(total);
        store.search_config_mut().named_graphs = true;
        let graph = store.graph_create("urn:graph:plane").unwrap();
        let turtle = (0..3)
            .map(|n| {
                format!(
                    "<urn:plane:{n}> <http://www.w3.org/2000/01/rdf-schema#label> \"plane {n}\" ."
                )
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
        assert_eq!(rows, 3, "unexpected scan cost with {total} outsiders");
    }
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

#[test]
fn broad_siblings_score_once_and_walk_independent_rankings() {
    let (mut store, all) = store(100);
    let shared = std::sync::Arc::new(super::super::RequestRanking::default());
    store.request_ranking = std::sync::Arc::downgrade(&shared);
    let query = vector(2);
    let search = |query: &[f32], even: bool| {
        store
            .vector_search_where(query, 13, None, &mut |id| Ok((id % 2 == 0) == even))
            .unwrap()
    };
    let expected = search(&query, false);
    let tx = store.conn.unchecked_transaction().unwrap();
    let (first, cost) = scored(|| search(&query, true));
    assert_eq!(cost, 100);
    assert!(first.iter().all(|m| m.entity_id % 2 == 0));
    let (second, cost) = scored(|| search(&query, false));
    assert_eq!(ids(&second), ids(&expected));
    assert_eq!(cost, 0, "sibling repeated the full vector scan");
    assert_eq!(scored(|| search(&vector(1), false)).1, 100);

    // Closing a current row does not bump the mutation epoch.
    tx.execute(
        "UPDATE vectors SET valid_to='2026-02-01' WHERE entity_id=?1",
        [all[0]],
    )
    .unwrap();
    assert_eq!(scored(|| search(&query, false)).1, 99);
    tx.rollback().unwrap();
    let tx = store.conn.unchecked_transaction().unwrap();
    tx.execute(
        "UPDATE vectors SET embedding=zeroblob(32) WHERE entity_id=?1",
        [all[0]],
    )
    .unwrap();
    assert_eq!(scored(|| search(&query, false)).1, 100);
}

#[test]
fn broad_members_never_score_outsiders() {
    let (store, all) = store(100);
    let query = vector(2);
    let members: HashSet<_> = all.iter().copied().step_by(2).collect();
    for at in [None, Some("2026-02-01")] {
        let expected = store
            .vector_search_where(&query, 13, at, &mut |id| {
                Ok(members.contains(&id) && id % 3 != 0)
            })
            .unwrap();
        super::SCORED_IDS.set(Some(Vec::new()));
        let (got, cost) = scored(|| {
            store
                .vector_search_among(&query, 13, at, &members, &mut |id| Ok(id % 3 != 0))
                .unwrap()
        });
        assert_eq!(ids(&got), ids(&expected));
        assert_eq!(cost, members.len());
        let scored = super::SCORED_IDS.take().unwrap();
        assert_eq!(scored.into_iter().collect::<HashSet<_>>(), members);
    }
}

#[test]
fn overlapping_broad_scopes_score_only_the_union_in_scan_order() {
    for (cached, total) in [
        (false, 100),
        (true, 100),
        (false, 200),
        (true, 200),
        (false, 500),
    ] {
        let (mut store, all) = store(total);
        store.search_config_mut().shared_vector_copy = cached;
        let query = vector(2);
        let left: HashSet<_> = all[..52].iter().copied().collect();
        let right: HashSet<_> = all[25..87].iter().copied().collect();
        let oracle = |set: &HashSet<i64>| {
            store
                .vector_search_where(&query, 41, None, &mut |id| Ok(set.contains(&id)))
                .unwrap()
        };
        let expected = [oracle(&left), oracle(&right)];
        let shared = std::sync::Arc::new(super::super::RequestRanking::default());
        store.request_ranking = std::sync::Arc::downgrade(&shared);
        let _tx = store.conn.unchecked_transaction().unwrap();
        use super::{DENSE_ROWS, IDENTITIES, OWNER_PROBES, REUSED, SQL_ROWS};
        for counter in [&SQL_ROWS, &IDENTITIES, &OWNER_PROBES, &DENSE_ROWS, &REUSED] {
            counter.set(0);
        }
        for ((scope, want), expected_cost) in
            [&left, &right].into_iter().zip(expected).zip([52, 35])
        {
            let (got, cost) = scored(|| {
                store
                    .vector_search_among(&query, 41, None, scope, &mut |_| Ok(true))
                    .unwrap()
            });
            assert_eq!(ids(&got), ids(&want));
            assert_eq!(
                cost,
                if total == 500 {
                    scope.len()
                } else {
                    expected_cost
                }
            );
        }
        let work = (
            SQL_ROWS.get(),
            IDENTITIES.get(),
            DENSE_ROWS.get(),
            REUSED.get(),
        );
        eprintln!(
            "total={total} cached={cached} work={work:?} owner probes={}",
            OWNER_PROBES.get()
        );
        if total == 500 {
            // Both scopes now qualify for independent sparse seeks.
            assert_eq!(work, (114, 0, 0, 0));
            assert_eq!(OWNER_PROBES.get(), 0);
        } else {
            assert_eq!(OWNER_PROBES.get(), 2 * (total / 4 + 1) + 25);
            let union = left.union(&right).count();
            let overlap = left.intersection(&right).count();
            assert_eq!(
                work,
                if cached {
                    (0, 2 * total, union, overlap)
                } else {
                    (union, 2 * total, 0, overlap)
                }
            );
        }
    }
}

#[test]
fn sibling_expiry_keeps_pinned_current_and_historical_rankings_separate() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("expiry.db");
    let path = file.to_str().unwrap();
    let writer = Store::open(path).unwrap();
    let id = writer.intern("urn:expiring").unwrap();
    let query = vector(1);
    writer
        .embed_entity(id, "current", &query, "2026-01-01")
        .unwrap();
    let shared = std::sync::Arc::new(super::super::RequestRanking::default());
    let open = || {
        let mut reader = Store::open_read_only(path).unwrap();
        reader.request_ranking = std::sync::Arc::downgrade(&shared);
        reader
    };
    let pinned = open();
    let _tx = pinned.conn.unchecked_transaction().unwrap();
    let search = |reader: &Store, at| {
        reader
            .vector_search_where(&query, 1, at, &mut |_| Ok(true))
            .unwrap()
    };
    let (before, cost) = scored(|| search(&pinned, None));
    assert_eq!(cost, 1);
    assert_eq!(before[0].entity_id, id);
    writer
        .conn
        .execute(
            "UPDATE vectors SET valid_to='2026-03-01' WHERE entity_id=?1",
            [id],
        )
        .unwrap();
    let fresh = open();
    let _fresh_tx = fresh.conn.unchecked_transaction().unwrap();
    assert!(search(&fresh, None).is_empty());
    let (historical, cost) = scored(|| search(&fresh, Some("2026-02-01")));
    assert_eq!(ids(&historical), ids(&before));
    assert_eq!(cost, 1);
    let (still_pinned, cost) = scored(|| search(&pinned, None));
    assert_eq!(ids(&still_pinned), ids(&before));
    assert_eq!(cost, 0);
}

#[test]
fn sibling_rowid_reuse_cannot_inherit_a_pinned_score() {
    for cached in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("reuse.db");
        let path = file.to_str().unwrap();
        let writer = Store::open(path).unwrap();
        let id = writer.intern("urn:reused").unwrap();
        let query = vector(1);
        let insert = |values: &[f32]| {
            writer
                .embed_entity(id, "same", values, "2026-01-01")
                .unwrap();
        };
        insert(&query);
        let shared = std::sync::Arc::new(super::super::RequestRanking::default());
        let open = || {
            let mut reader = Store::open_read_only(path).unwrap();
            reader.search_config_mut().shared_vector_copy = cached;
            reader.request_ranking = std::sync::Arc::downgrade(&shared);
            reader
        };
        let search = |reader: &Store| {
            ids(&reader
                .vector_search_where(&query, 1, None, &mut |_| Ok(true))
                .unwrap())
        };
        let independent = || {
            let mut reader = Store::open_read_only(path).unwrap();
            reader.search_config_mut().shared_vector_copy = false;
            search(&reader)
        };
        let before = independent();
        let pinned = open();
        // Warm the optional dense copy before pinning the reader.
        assert_eq!(search(&pinned), before);
        let _tx = pinned.conn.unchecked_transaction().unwrap();
        let original = pinned.current_vector_identities().unwrap();
        assert_eq!(scored(|| search(&pinned)), (before.clone(), 1));
        writer.conn.execute("DELETE FROM vectors", []).unwrap();
        insert(&vector(3));
        let after = independent();
        assert_ne!(before, after);
        let fresh = open();
        assert_eq!(search(&fresh), after);
        let _fresh_tx = fresh.conn.unchecked_transaction().unwrap();
        assert_eq!(fresh.current_vector_identities().unwrap(), original);
        assert_eq!(scored(|| search(&fresh)), (after, 1));
        assert_eq!(scored(|| search(&pinned)), (before, 0));
    }
}
