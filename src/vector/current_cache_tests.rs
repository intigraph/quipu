//! The shared copy scores exactly like the `SQLite` scan, follows writes in
//! place, and never takes in uncommitted rows.
use super::BUILDS;
use crate::Store;
use crate::vector::KnowledgeVectorStore;

const DIM: usize = 12;
const CURRENT: &str = "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL";

fn vector(seed: usize) -> Vec<f32> {
    (0..DIM)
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
            .embed_entity(id, &format!("e{n}"), &vector(n % 5), "2026-01-01")
            .unwrap();
        ids.push(id);
    }
    (store, ids)
}

fn bits(scores: &[(i64, f64)]) -> Vec<(i64, u64)> {
    scores.iter().map(|(id, s)| (*id, s.to_bits())).collect()
}

/// The copy's scores, and the number of full rebuilds it took to get them.
fn cached(store: &Store, query: &[f32]) -> (Option<Vec<(i64, u64)>>, usize) {
    BUILDS.with(|c| c.set(0));
    let scores = store.cached_current_scores(query).unwrap();
    (
        scores.as_deref().map(bits),
        BUILDS.with(std::cell::Cell::get),
    )
}

fn sql(store: &Store, query: &[f32]) -> Vec<(i64, u64)> {
    bits(&store.score_vector_rows(CURRENT, query, None).unwrap())
}

#[test]
fn copy_scores_are_bit_identical_to_the_sql_scan_in_scan_order() {
    // 203 rows: not a multiple of the 8-row block, so the tail path runs too.
    let (store, _) = store(203);
    let query = vector(2);
    let (scores, builds) = cached(&store, &query);
    assert_eq!(builds, 1);
    assert_eq!(scores.unwrap(), sql(&store, &query));
    let (again, builds) = cached(&store, &query);
    assert_eq!(builds, 0, "an unchanged store reuses the copy");
    assert_eq!(again.unwrap(), sql(&store, &query));
    let ranked = store.vector_search(&query, 9, None).unwrap();
    assert_eq!(ranked.len(), 9);
}

#[test]
fn writes_refresh_the_copy_in_place() {
    let (store, ids) = store(120);
    let query = vector(4);
    cached(&store, &query);
    // Close some, re-embed one, add new entities: no rebuild, same scores.
    for id in ids.iter().step_by(7) {
        store.close_embedding(*id, "2026-02-01").unwrap();
    }
    store
        .embed_entity(ids[3], "again", &vector(9), "2026-03-01")
        .unwrap();
    for n in 0..5 {
        let id = store.intern(&format!("urn:new:{n}")).unwrap();
        store
            .embed_entity(id, "new", &vector(n), "2026-03-01")
            .unwrap();
    }
    let (scores, builds) = cached(&store, &query);
    assert_eq!(builds, 0, "closed and appended rows are applied in place");
    assert_eq!(scores.unwrap(), sql(&store, &query));
    // Closing past a quarter of the rows compacts the copy; still exact.
    for id in ids.iter().take(60) {
        store.close_embedding(*id, "2026-04-01").unwrap();
    }
    let (scores, builds) = cached(&store, &query);
    assert_eq!(builds, 0);
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

#[test]
fn a_reused_rowid_rebuilds_the_copy() {
    let (store, ids) = store(40);
    let query = vector(1);
    cached(&store, &query);
    // Deleting the highest row lets the next insert reuse its rowid.
    let last = *ids.last().unwrap();
    store
        .conn
        .execute("DELETE FROM vectors WHERE entity_id = ?1", [last])
        .unwrap();
    store
        .embed_entity(last, "replaced", &vector(3), "2026-05-01")
        .unwrap();
    let (scores, builds) = cached(&store, &query);
    assert_eq!(
        builds, 1,
        "a rowid at or below the high-water mark rebuilds"
    );
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

#[test]
fn an_open_transaction_never_changes_the_copy() {
    let (store, _) = store(30);
    let query = vector(0);
    let (committed, _) = cached(&store, &query);
    store.conn.execute_batch("BEGIN").unwrap();
    // Unchanged inside the transaction: the copy still answers.
    assert_eq!(cached(&store, &query).0, committed);
    let id = store.intern("urn:uncommitted").unwrap();
    store
        .embed_entity(id, "pending", &vector(2), "2026-06-01")
        .unwrap();
    let (inside, builds) = cached(&store, &query);
    assert_eq!((inside, builds), (None, 0), "uncommitted rows scan SQLite");
    store.conn.execute_batch("ROLLBACK").unwrap();
    let (after, builds) = cached(&store, &query);
    assert_eq!(builds, 0, "the copy was never touched");
    assert_eq!(after, committed);
}

#[test]
fn mixed_dimensions_fall_back_and_a_query_mismatch_errors_like_sql() {
    let (store, _) = store(10);
    let wrong = vec![1.0f32; DIM + 1];
    let from_copy = store.cached_current_scores(&wrong).unwrap_err();
    let from_sql = store.score_vector_rows(CURRENT, &wrong, None).unwrap_err();
    assert_eq!(from_copy.to_string(), from_sql.to_string());
    let id = store.intern("urn:short").unwrap();
    store
        .embed_entity(id, "short", &[1.0, 2.0], "2026-01-01")
        .unwrap();
    let query = vector(1);
    assert_eq!(cached(&store, &query).0, None, "mixed widths scan SQLite");
    assert_eq!(
        cached(&store, &query).1,
        0,
        "and are not rebuilt per search"
    );
}

#[test]
fn an_empty_store_scores_nothing() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(cached(&store, &vector(0)).0, Some(Vec::new()));
}

#[test]
fn compact_and_legacy_paths_preserve_ranking_and_follow_trigger_updates() {
    for compact in [false, true] {
        let (mut store, ids) = store(41);
        store.ensure_compact_vectors().unwrap();
        store.search_config_mut().compact_vectors = compact;
        let query = vector(2);
        for update in [false, true] {
            if update {
                store.close_embedding(ids[0], "2026-02-01").unwrap();
                store
                    .embed_entity(ids[3], "new", &vector(4), "2026-03-01")
                    .unwrap();
            }
            store.search_config_mut().shared_vector_copy = true;
            let copied = store.vector_search(&query, 41, None).unwrap();
            assert!(cached(&store, &query).0.is_some());
            store.search_config_mut().shared_vector_copy = false;
            assert!(cached(&store, &query).0.is_none());
            let scanned = store.vector_search(&query, 41, None).unwrap();
            let fingerprint = |rows: Vec<crate::vector::VectorMatch>| {
                rows.into_iter()
                    .map(|row| (row.entity_id, row.score.to_bits(), row.text))
                    .collect::<Vec<_>>()
            };
            assert_eq!(fingerprint(copied), fingerprint(scanned));
        }
    }
}
