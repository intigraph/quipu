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
fn a_search_shard_read_snapshot_builds_and_reuses_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let writer = Store::open(path).unwrap();
    for n in 0..40 {
        let id = writer.intern(&format!("urn:shard:{n}")).unwrap();
        writer
            .embed_entity(id, "e", &vector(n % 5), "2026-01-01")
            .unwrap();
    }
    // Each `/search` shard reads inside its own snapshot transaction.
    let reader = Store::open_read_only(path).unwrap();
    let query = vector(1);
    let first = reader.conn.unchecked_transaction().unwrap();
    let (scores, builds) = cached(&reader, &query);
    assert_eq!(builds, 1, "a committed read snapshot builds the copy");
    assert_eq!(scores.unwrap(), sql(&reader, &query));
    first.rollback().unwrap();
    let second = reader.conn.unchecked_transaction().unwrap();
    let (scores, builds) = cached(&reader, &query);
    assert_eq!(builds, 0, "the next shard snapshot reuses it");
    assert_eq!(scores.unwrap(), sql(&reader, &query));
    second.rollback().unwrap();
    // A write committed between requests is applied in place, not rebuilt.
    let id = writer.intern("urn:shard:new").unwrap();
    writer
        .embed_entity(id, "new", &vector(7), "2026-02-01")
        .unwrap();
    let third = reader.conn.unchecked_transaction().unwrap();
    let (scores, builds) = cached(&reader, &query);
    assert_eq!(builds, 0);
    assert_eq!(scores.unwrap(), sql(&reader, &query));
    third.rollback().unwrap();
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
fn identical_identity_after_close_prune_reinsert_uses_new_bytes() {
    for compact in [false, true] {
        let mut store = Store::open_in_memory().unwrap();
        store.ensure_compact_vectors().unwrap();
        store.search_config_mut().compact_vectors = compact;
        let id = store.intern("urn:reused").unwrap();
        let since = "2026-01-01";
        store.embed_entity(id, "old", &[1.0, 0.0], since).unwrap();
        let identity = store.current_vector_identities().unwrap();
        assert_eq!(
            cached(&store, &[1.0, 0.0]).0.unwrap(),
            sql(&store, &[1.0, 0.0])
        );
        store.close_embedding(id, "2026-02-01").unwrap();
        assert_eq!(
            store.prune_superseded_vectors(1, "2026-03-01", 10).unwrap(),
            1
        );
        store.embed_entity(id, "new", &[0.0, 1.0], since).unwrap();
        assert_eq!(store.current_vector_identities().unwrap(), identity);
        let expected = vec![(id, 0.0f64.to_bits())];
        assert_eq!(sql(&store, &[1.0, 0.0]), expected);
        assert_eq!(cached(&store, &[1.0, 0.0]).0.unwrap(), expected);
    }
}

#[test]
fn destructive_writes_and_rollback_preserve_sql_parity() {
    for compact in [false, true] {
        let (mut store, ids) = store(12);
        store.ensure_compact_vectors().unwrap();
        store.search_config_mut().compact_vectors = compact;
        let query = vector(1);
        let (original, _) = cached(&store, &query);
        store.conn.execute_batch("BEGIN").unwrap();
        store
            .conn
            .execute(
                "UPDATE vectors SET embedding = ?1 WHERE entity_id = ?2",
                rusqlite::params![crate::vector::f32_slice_to_bytes(&vector(4)), ids[0]],
            )
            .unwrap();
        assert_eq!(cached(&store, &query), (None, 0));
        store.conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(cached(&store, &query), (original, 0));
        // REPLACE can delete without firing DELETE triggers. The insertion
        // high-water check must detect reuse even with recursive triggers off.
        store
            .conn
            .execute_batch("PRAGMA recursive_triggers = OFF")
            .unwrap();
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO vectors(rowid, entity_id, text, embedding, valid_from) \
             SELECT rowid, entity_id, text, ?1, valid_from FROM vectors WHERE entity_id = ?2",
                rusqlite::params![crate::vector::f32_slice_to_bytes(&vector(3)), ids[0]],
            )
            .unwrap();
        let (scores, builds) = cached(&store, &query);
        assert_eq!(builds, 1);
        assert_eq!(scores.unwrap(), sql(&store, &query));
        store
            .conn
            .execute(
                "UPDATE vectors SET embedding = ?1 WHERE entity_id = ?2",
                rusqlite::params![crate::vector::f32_slice_to_bytes(&vector(2)), ids[1]],
            )
            .unwrap();
        assert_eq!(cached(&store, &query).0.unwrap(), sql(&store, &query));
    }
}

#[test]
fn incomplete_epoch_schema_falls_back_to_sql() {
    let (store, _) = store(10);
    cached(&store, &vector(0));
    store
        .conn
        .execute_batch("DROP TRIGGER vector_cache_update")
        .unwrap();
    assert_eq!(cached(&store, &vector(0)), (None, 0));
    store
        .conn
        .execute(
            "UPDATE vectors SET embedding = ?1",
            [crate::vector::f32_slice_to_bytes(&vector(3))],
        )
        .unwrap();
    store
        .conn
        .execute_batch(crate::vector::VECTORS_SQL)
        .unwrap();
    assert_eq!(
        cached(&store, &vector(0)).0.unwrap(),
        sql(&store, &vector(0))
    );
    store
        .conn
        .execute_batch("DROP TABLE vector_cache_state")
        .unwrap();
    assert_eq!(cached(&store, &vector(0)), (None, 0));
}

#[test]
fn pooled_readers_observe_pruning_and_reinsertion_in_their_own_snapshot() {
    for compact in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let path = path.to_str().unwrap();
        let writer = Store::open(path).unwrap();
        writer.ensure_compact_vectors().unwrap();
        let id = writer.intern("urn:pooled").unwrap();
        writer
            .embed_entity(id, "old", &[1.0, 0.0], "2026-01-01")
            .unwrap();
        let mut old = Store::open_read_only(path).unwrap();
        let mut new = Store::open_read_only(path).unwrap();
        old.search_config_mut().compact_vectors = compact;
        new.search_config_mut().compact_vectors = compact;
        let query = [1.0, 0.0];
        let original = cached(&old, &query).0;
        old.conn.execute_batch("BEGIN").unwrap();
        assert_eq!(cached(&old, &query).0, original);
        writer.close_embedding(id, "2026-02-01").unwrap();
        assert!(cached(&new, &query).0.unwrap().is_empty());
        assert_eq!(
            writer
                .prune_superseded_vectors(1, "2026-03-01", 10)
                .unwrap(),
            1
        );
        assert!(cached(&new, &query).0.unwrap().is_empty());
        writer
            .embed_entity(id, "new", &[0.0, 1.0], "2026-01-01")
            .unwrap();
        assert_eq!(cached(&new, &query).0.unwrap(), sql(&new, &query));
        // An older read snapshot scores its own committed rows exactly.
        assert_eq!(
            cached(&old, &query).0.unwrap(),
            sql(&old, &query),
            "old transactions score their own snapshot"
        );
        assert_eq!(sql(&old, &query), original.unwrap());
        old.conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(cached(&old, &query).0.unwrap(), sql(&old, &query));
        for reader in [&mut old, &mut new] {
            let copied = reader.vector_search(&query, 10, None).unwrap();
            reader.search_config_mut().shared_vector_copy = false;
            let scanned = reader.vector_search(&query, 10, None).unwrap();
            assert_eq!(copied[0].score.to_bits(), scanned[0].score.to_bits());
            assert_eq!(copied[0].text, "new");
            assert_eq!(copied[0].text, scanned[0].text);
        }
    }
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

/// Episode resolution's batched search reads the shared copy, once checked per
/// batch, and ranks exactly like the `SQLite` batch scan, ties included.
#[test]
fn batch_search_uses_the_copy_and_matches_the_sql_batch_scan() {
    // `seed % 5` repeats, so most scores tie and scan order decides them.
    let (mut store, ids) = store(203);
    for id in ids.iter().step_by(11) {
        store.close_embedding(*id, "2026-02-01").unwrap();
    }
    let queries: Vec<Vec<f32>> = (0..6).map(vector).collect();
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    let signature = |batch: Vec<Vec<crate::vector::VectorMatch>>| -> Vec<Vec<(i64, u64, String)>> {
        batch
            .into_iter()
            .map(|rows| {
                rows.into_iter()
                    .map(|m| (m.entity_id, m.score.to_bits(), m.text))
                    .collect()
            })
            .collect()
    };
    for limit in [0, 1, 7, 40, 500] {
        store.search_config_mut().shared_vector_copy = false;
        BUILDS.with(|c| c.set(0));
        let sql = signature(store.vector_search_batch(&refs, limit, None).unwrap());
        assert_eq!(BUILDS.with(std::cell::Cell::get), 0);
        store.search_config_mut().shared_vector_copy = true;
        let copy = signature(store.vector_search_batch(&refs, limit, None).unwrap());
        assert_eq!(copy, sql, "limit {limit}");
        for (query, rows) in refs.iter().zip(&copy) {
            let single = signature(vec![store.vector_search(query, limit, None).unwrap()]);
            assert_eq!(&single[0], rows, "limit {limit}");
        }
    }
    BUILDS.with(|c| c.set(0));
    let ranked = store.cached_current_tops(&refs, 7, None).unwrap().unwrap();
    assert_eq!(ranked.len(), refs.len());
    assert_eq!(
        BUILDS.with(std::cell::Cell::get),
        0,
        "an unchanged store reuses the copy for the whole batch"
    );
}

/// Hold the shared copy's lock on another thread for `hold`, then release it.
fn hold_slot(
    store: &Store,
    exclusive: bool,
    hold: std::time::Duration,
) -> std::thread::JoinHandle<()> {
    let slot = store.vector_cache_slot().unwrap();
    let (held, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        if exclusive {
            let _guard = slot.write();
            held.send(()).unwrap();
            std::thread::sleep(hold);
        } else {
            let _guard = slot.read();
            held.send(()).unwrap();
            std::thread::sleep(hold);
        }
    });
    wait.recv().unwrap();
    holder
}

#[test]
fn a_busy_copy_is_awaited_instead_of_scanning_sqlite() {
    // A connection refreshing the copy holds it exclusively. A concurrent
    // search used to scan every vector blob through its own page cache.
    let (store, _) = store(64);
    let query = vector(1);
    cached(&store, &query);
    let holder = hold_slot(&store, true, std::time::Duration::from_millis(150));
    let (scores, builds) = cached(&store, &query);
    holder.join().unwrap();
    assert_eq!(builds, 0);
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

#[test]
fn a_refresh_waits_for_readers_scoring_the_copy() {
    // After a commit the next reader must refresh while others still score.
    let (store, ids) = store(64);
    let query = vector(2);
    cached(&store, &query);
    store.close_embedding(ids[5], "2026-02-01").unwrap();
    let id = store.intern("urn:new:busy").unwrap();
    store
        .embed_entity(id, "new", &vector(3), "2026-02-01")
        .unwrap();
    let holder = hold_slot(&store, false, std::time::Duration::from_millis(150));
    let (scores, builds) = cached(&store, &query);
    holder.join().unwrap();
    assert_eq!(builds, 0, "the copy is refreshed in place, not rebuilt");
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

#[test]
fn copy_contention_respects_request_deadline() {
    use std::time::{Duration, Instant};

    let (store, ids) = store(64);
    let query = vector(1);
    let slot = store.vector_cache_slot().unwrap();
    for cold in [true, false] {
        if !cold {
            store.close_embedding(ids[0], "2026-02-01").unwrap();
        }
        // Block the initial read on cold start, or the refresh after a write.
        let writer = cold.then(|| slot.write());
        let reader = (!cold).then(|| slot.read());
        let deadline =
            crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(25)));
        let start = Instant::now();
        let result = store.vector_search(&query, 9, None);
        let elapsed = start.elapsed();
        drop((deadline, reader, writer));
        eprintln!(
            "cold={cold} elapsed={elapsed:?} timeout={}",
            matches!(result, Err(crate::Error::RequestTimeout { .. }))
        );
        assert!(matches!(
            result,
            Err(crate::Error::RequestTimeout { limit_ms: 25, .. })
        ));
        assert!(elapsed < Duration::from_secs(1));
        assert!(store.conn.is_autocommit());
        assert_eq!(cached(&store, &query).0.unwrap(), sql(&store, &query));
    }
}

#[test]
fn expired_sql_scan_scores_no_rows() {
    use crate::vector::members::ROWS_SCORED;
    let (store, _) = store(256);
    let query = vector(1);
    ROWS_SCORED.with(|rows| rows.set(0));
    let _deadline = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
    let result = store.score_vector_rows(CURRENT, &query, None);
    ROWS_SCORED.with(|rows| assert_eq!(rows.get(), 0));
    assert!(matches!(result, Err(crate::Error::RequestTimeout { .. })));
}

#[test]
fn expiry_during_scope_filter_returns_no_partial_ranking() {
    let (store, _) = store(64);
    let mut deadline = None;
    let mut calls = 0;
    let result = store.vector_search_where(&vector(1), 9, None, &mut |_| {
        calls += 1;
        if calls == 1 {
            deadline = Some(crate::time::set_request_deadline(Some(
                crate::time::Deadline::after_millis(0),
            )));
        }
        Ok(calls == 1)
    });
    drop(deadline);
    assert_eq!(calls, 1);
    assert!(matches!(result, Err(crate::Error::RequestTimeout { .. })));
}

#[test]
fn expired_copy_reads_abort_before_scoring() {
    let (store, _) = store(64);
    let epoch = store.vector_cache_epoch().unwrap().unwrap();
    let _deadline = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
    assert!(matches!(
        store.current_vector_identities(),
        Err(crate::Error::RequestTimeout { .. })
    ));
    assert!(matches!(
        super::Snapshot::build(&store.conn, false, epoch),
        Err(crate::Error::RequestTimeout { .. })
    ));
}

/// The deletion trigger stores had before closed rows were exempted.
const EVERY_DELETE: &str = "DROP TRIGGER vector_cache_delete;
    CREATE TRIGGER vector_cache_delete AFTER DELETE ON vectors BEGIN
        UPDATE vector_cache_state SET epoch = epoch + 1 WHERE id = 1; END;";

#[test]
fn pruning_superseded_rows_keeps_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let query = vector(1);
    let mut ids = Vec::new();
    {
        let store = Store::open(path).unwrap();
        for n in 0..40 {
            let id = store.intern(&format!("urn:prune:{n}")).unwrap();
            store
                .embed_entity(id, "e", &vector(n), "2026-01-01")
                .unwrap();
            ids.push(id);
        }
        // An upgraded store arrives with the old trigger.
        store.conn.execute_batch(EVERY_DELETE).unwrap();
    }
    let store = Store::open(path).unwrap();
    for id in &ids[..6] {
        store.close_embedding(*id, "2026-02-01").unwrap();
    }
    cached(&store, &query);
    for _ in 0..3 {
        assert_eq!(
            store.prune_superseded_vectors(1, "2026-03-01", 2).unwrap(),
            2
        );
        let (scores, builds) = cached(&store, &query);
        assert_eq!(builds, 0, "a retention batch must not discard the copy");
        assert_eq!(scores.unwrap(), sql(&store, &query));
    }
    // Deleting a current row still does.
    store
        .conn
        .execute("DELETE FROM vectors WHERE entity_id = ?1", [ids[20]])
        .unwrap();
    let (scores, builds) = cached(&store, &query);
    assert_eq!(builds, 1);
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

/// Without a deletion epoch, the insert alone must reveal a reused rowid, even
/// to a copy that never observed the row closed or gone.
#[test]
fn a_rowid_reused_after_pruning_is_detected_by_the_insert() {
    let (store, ids) = store(40);
    let query = vector(1);
    cached(&store, &query);
    let last = *ids.last().unwrap();
    let before = store.current_vector_identities().unwrap();
    store.close_embedding(last, "2026-02-01").unwrap();
    store.prune_superseded_vectors(1, "2026-03-01", 10).unwrap();
    store
        .embed_entity(last, "new", &vector(3), "2026-01-01")
        .unwrap();
    assert_eq!(store.current_vector_identities().unwrap(), before);
    let (scores, builds) = cached(&store, &query);
    assert_eq!(builds, 1);
    assert_eq!(scores.unwrap(), sql(&store, &query));
}

#[test]
fn a_search_during_the_startup_load_waits_for_it_past_the_ordinary_cap() {
    use std::time::{Duration, Instant};
    let (store, _) = store(64);
    let query = vector(1);
    cached(&store, &query);
    let slot = store.vector_cache_slot().unwrap();
    let hold = super::COPY_WAIT + Duration::from_millis(300);
    let (locked, ready) = std::sync::mpsc::channel();
    let holder = std::thread::spawn({
        let slot = std::sync::Arc::clone(&slot);
        move || {
            let _loading = super::Loading::start(std::sync::Arc::clone(&slot));
            let _busy = slot.write();
            locked.send(()).unwrap();
            std::thread::sleep(hold);
        }
    });
    ready.recv().unwrap();
    // A request budget still bounds the wait.
    let budget = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(25)));
    let start = Instant::now();
    assert!(matches!(
        store.cached_current_scores(&query),
        Err(crate::Error::RequestTimeout { .. })
    ));
    assert!(start.elapsed() < super::COPY_WAIT);
    drop(budget);
    let (scores, builds) = cached(&store, &query);
    holder.join().unwrap();
    assert_eq!(builds, 0);
    assert_eq!(scores.expect("no SQLite scan"), sql(&store, &query));
    assert!(!slot.loading.load(std::sync::atomic::Ordering::Acquire));
}
