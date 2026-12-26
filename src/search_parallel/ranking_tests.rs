//! Graphs of one request share one vector ranking without changing a row.
use super::*;
use crate::snapshot_pin::SnapshotPin;
use crate::vector::shared_ranking::{Rankings, counts};

const GRAPHS: [&str; 3] = [ROOT, "urn:rank:a", "urn:rank:b"];
/// Too small to rank the whole store; scores its own members.
const SMALL: &str = "urn:rank:small";

/// Three graphs of twenty entities, interleaved in the table, and a small one. Vectors repeat
/// every seven entities, so many scores tie and only scan order decides them.
fn ranked_fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("rank.db").to_str().unwrap()).unwrap();
    store.initialize_lexical_index().unwrap();
    for n in 0..66 {
        let entity = format!("urn:entity:{:02}", (n * 37) % 66);
        let graph = if n % 11 == 10 { SMALL } else { GRAPHS[n % 3] };
        let text = if n % 4 == 0 {
            "blue whale"
        } else {
            "grey seal"
        };
        add(&mut store, (graph != ROOT).then_some(graph), &entity, text);
        let id = store.lookup(&entity).unwrap().unwrap();
        store
            .vector_store()
            .embed_entity(id, text, &[1.0, (n % 7) as f32 * 0.3], AT)
            .unwrap();
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    store.ensure_compact_vectors().unwrap();
    (dir, store)
}

fn input(mode: &str, limit: usize) -> Value {
    let mut input = json!({"mode":mode,"query":"whale","limit":limit,"verbose":true});
    if mode != "keyword" {
        input["embedding"] = json!([1.0, 0.4]);
    }
    input
}

/// One graph's answer, on its own reader and snapshot, as a shard runs it.
fn shard(
    path: &str,
    input: &Value,
    config: &crate::SearchConfig,
    share: Option<&Arc<Rankings>>,
) -> String {
    let mut reader = Store::open_read_only(path).unwrap();
    *reader.search_config_mut() = config.clone();
    let version = share.map(|s| s.version().unwrap());
    let _snapshot = reader.conn.unchecked_transaction().unwrap();
    reader.latest_tx_id().unwrap();
    let _attached = share.map(|s| s.attach(&reader, version.unwrap()).expect("same state"));
    crate::tool_search(&reader, input).unwrap().to_string()
}

#[test]
fn a_shared_ranking_gives_every_graph_its_own_unchanged_answer() {
    let (_dir, store) = ranked_fixture();
    let path = store.conn.path().unwrap();
    for (copy, compact) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut config = store.search_config().clone();
        config.parallel = false;
        config.shared_vector_copy = copy;
        config.compact_vectors = compact;
        for mode in ["keyword", "semantic", "hybrid"] {
            for (limit, at) in [(1, None), (5, None), (50, None), (5, Some(AT))] {
                let share = Rankings::new(SnapshotPin::start(path).unwrap());
                counts::reset(path);
                let request = |graph: &str| {
                    let mut request = input(mode, limit);
                    request["graph"] = json!(graph);
                    if let Some(at) = at {
                        request["valid_at"] = json!(at);
                    }
                    request
                };
                // The small graph runs before and after the ranking exists.
                let order = [SMALL, GRAPHS[0], GRAPHS[1], GRAPHS[2], SMALL];
                let shared: Vec<_> = order
                    .iter()
                    .map(|g| shard(path, &request(g), &config, Some(&share)))
                    .collect();
                let rankings = counts::finish(path);
                let alone: Vec<_> = order
                    .iter()
                    .map(|g| shard(path, &request(g), &config, None))
                    .collect();
                assert_eq!(shared, alone, "{mode} limit={limit} at={at:?}");
                assert_eq!(rankings, usize::from(mode != "keyword"), "{mode}");
            }
        }
    }
}

#[test]
fn a_request_over_several_graphs_ranks_the_vectors_once() {
    let (_dir, store) = ranked_fixture();
    let path = store.conn.path().unwrap();
    for (mode, expected) in [("keyword", 0), ("semantic", 1), ("hybrid", 1)] {
        let mut request = input(mode, 10);
        request["graphs"] = json!([GRAPHS[0], GRAPHS[1], GRAPHS[2], SMALL]);
        counts::reset(path);
        let out = crate::tool_search(&store, &request).unwrap();
        assert_eq!(counts::finish(path), expected, "{mode}");
        assert_eq!(out["search_scope"]["searched"], 4, "{out}");
        assert_eq!(out["search_scope"]["partial"], false, "{out}");
        for reader in store.search_readers.borrow().values() {
            let guard = reader.lock().unwrap();
            let reader = guard.as_ref().unwrap();
            assert!(reader.vector_ranking.borrow().is_none(), "still attached");
        }
    }
}

#[test]
fn another_query_or_snapshot_never_reads_the_ranking() {
    let (_dir, store) = ranked_fixture();
    let path = store.conn.path().unwrap();
    let mut config = store.search_config().clone();
    config.parallel = false;
    let share = Rankings::new(SnapshotPin::start(path).unwrap());
    let mut request = input("semantic", 5);
    let first = shard(path, &request, &config, Some(&share));
    request["embedding"] = json!([-1.0, 0.4]);
    let other = shard(path, &request, &config, Some(&share));
    assert_ne!(first, other);
    assert_eq!(other, shard(path, &request, &config, None));

    let version = share.version().unwrap();
    store.intern("urn:rank:after").unwrap();
    let reader = Store::open_read_only(path).unwrap();
    assert!(share.attach(&reader, version).is_none(), "no snapshot");
    let _snapshot = reader.conn.unchecked_transaction().unwrap();
    reader.latest_tx_id().unwrap();
    assert!(share.attach(&reader, version).is_none(), "a commit between");
}

#[test]
fn readers_that_start_after_a_commit_share_a_new_ranking() {
    let (_dir, store) = ranked_fixture();
    let path = store.conn.path().unwrap();
    let mut config = store.search_config().clone();
    config.parallel = false;
    for (mode, entity) in [("semantic", "urn:entity:37"), ("hybrid", "urn:entity:08")] {
        let share = Rankings::new(SnapshotPin::start(path).unwrap());
        let read = |graph: &str, share: Option<&Arc<Rankings>>| {
            let mut request = input(mode, 5);
            request["graph"] = json!(graph);
            shard(path, &request, &config, share)
        };
        counts::reset(path);
        read(GRAPHS[0], Some(&share));
        assert_eq!(counts::finish(path), 1, "{mode}");

        // The best match for the query, in a graph that is read after it.
        let id = store.lookup(entity).unwrap().unwrap();
        store
            .vector_store()
            .embed_entity(id, "blue whale", &[1.0, 0.4], "2026-12-03T00:00:00Z")
            .unwrap();
        counts::reset(path);
        let shared: Vec<_> = GRAPHS.iter().map(|g| read(g, Some(&share))).collect();
        // One more ranking for the commit, not one for every graph after it.
        assert_eq!(counts::finish(path), 1, "{mode}");
        let alone: Vec<_> = GRAPHS.iter().map(|g| read(g, None)).collect();
        assert_eq!(shared, alone, "{mode}");
    }
}
