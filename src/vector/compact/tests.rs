use rusqlite::params;

use crate::store::Store;
use crate::vector::{KnowledgeVectorStore, VectorMatch, f32_slice_to_bytes};

type Row = (i64, String, Vec<u8>);
type Step = Box<dyn Fn(&Store)>;

fn mirror(store: &Store) -> Vec<Row> {
    rows(
        store,
        "SELECT entity_id, valid_from, embedding FROM vectors_current ORDER BY 1, 2",
    )
}

fn source(store: &Store) -> Vec<Row> {
    rows(
        store,
        "SELECT entity_id, valid_from, embedding FROM vectors WHERE valid_to IS NULL ORDER BY 1, 2",
    )
}

fn rows(store: &Store, sql: &str) -> Vec<Row> {
    let mut stmt = store.conn.prepare(sql).unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

fn insert(store: &Store, id: i64, text: &str, embedding: &[f32], from: &str, to: Option<&str>) {
    store
        .conn
        .execute(
            "INSERT OR REPLACE INTO vectors (entity_id, text, embedding, valid_from, valid_to) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, text, f32_slice_to_bytes(embedding), from, to],
        )
        .unwrap();
}

fn signature(rows: &[VectorMatch]) -> Vec<(i64, u64, String, String)> {
    rows.iter()
        .map(|r| {
            (
                r.entity_id,
                r.score.to_bits(),
                r.text.clone(),
                r.valid_from.clone(),
            )
        })
        .collect()
}

/// The ranking oracle with equal-score runs ordered by entity id: the order
/// the compact scan promises. Scores, membership and every untied position
/// come from the frozen legacy scan.
fn canonical_oracle(
    store: &Store,
    query: &[f32],
    limit: usize,
    keep: impl Fn(i64) -> bool,
) -> Vec<VectorMatch> {
    let mut all = store
        .legacy_scan_vectors(query, usize::MAX, None, None)
        .unwrap();
    all.retain(|m| keep(m.entity_id));
    all.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.entity_id.cmp(&b.entity_id))
    });
    all.truncate(limit);
    all
}

/// Embeddings with deliberate exact ties: several entities share a vector.
fn embedding(id: i64) -> Vec<f32> {
    let seed = (id % 7) as f32;
    (0..16)
        .map(|i| (seed * 0.37 + i as f32 * 0.21).sin())
        .collect()
}

/// A store whose rowid order differs from entity-id order: entities are
/// written in descending id order, several are re-embedded (closing the old
/// version), and two entities hold two current rows at once.
fn fixture(store: &Store) {
    for id in (1..=40_i64).rev() {
        insert(
            store,
            id,
            &format!("e{id} v0"),
            &embedding(id),
            "2026-01-01",
            None,
        );
    }
    for id in [3_i64, 17, 29] {
        store.close_embedding(id, "2026-02-01").unwrap();
        insert(
            store,
            id,
            &format!("e{id} v1"),
            &embedding(id + 1),
            "2026-02-01",
            None,
        );
    }
    for id in [8_i64, 21] {
        insert(
            store,
            id,
            &format!("e{id} dup"),
            &embedding(id + 3),
            "2026-03-01",
            None,
        );
    }
}

#[test]
fn default_off_installs_nothing_and_searches_vectors() {
    let store = Store::open_in_memory().unwrap();
    fixture(&store);
    assert!(!store.search_config().compact_vectors);
    assert!(!store.compact_vectors_installed().unwrap());
    let exists: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'vectors_current%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(exists, 0, "nothing is created, and writes are not doubled");
    let query = embedding(2);
    let legacy = store.legacy_scan_vectors(&query, 10, None, None).unwrap();
    assert_eq!(
        signature(&store.vector_search(&query, 10, None).unwrap()),
        signature(&legacy)
    );
}

#[test]
fn mirror_tracks_every_write_to_vectors() {
    let store = Store::open_in_memory().unwrap();
    fixture(&store);
    assert_eq!(store.ensure_compact_vectors().unwrap(), 42);
    assert_eq!(mirror(&store), source(&store), "backfill");
    let steps: Vec<Step> = vec![
        Box::new(|s| {
            s.embed_entity(99, "new", &embedding(5), "2026-04-01")
                .unwrap();
        }),
        Box::new(|s| {
            s.embed_entity(99, "same key", &embedding(6), "2026-04-01")
                .unwrap();
        }),
        Box::new(|s| s.close_embedding(99, "2026-05-01").unwrap()),
        // A replace that lands a closed row on a current key.
        Box::new(|s| {
            insert(
                s,
                8,
                "closed",
                &embedding(1),
                "2026-03-01",
                Some("2026-06-01"),
            );
        }),
        Box::new(|s| {
            s.conn
                .execute(
                    "UPDATE vectors SET valid_to = NULL WHERE entity_id = 99",
                    [],
                )
                .unwrap();
        }),
        Box::new(|s| {
            s.conn
                .execute(
                    "UPDATE vectors SET text = 'text only' WHERE entity_id = 10",
                    [],
                )
                .unwrap();
        }),
        Box::new(|s| {
            s.conn
                .execute(
                    "UPDATE vectors SET entity_id = 140 WHERE entity_id = 40",
                    [],
                )
                .unwrap();
        }),
        // Retention pruning and every other removal is a DELETE.
        Box::new(|s| {
            s.conn
                .execute("DELETE FROM vectors WHERE entity_id IN (3, 21)", [])
                .unwrap();
        }),
    ];
    for (index, step) in steps.iter().enumerate() {
        step(&store);
        assert_eq!(mirror(&store), source(&store), "after step {index}");
    }
    assert_eq!(
        store.ensure_compact_vectors().unwrap(),
        source(&store).len()
    );
}

#[test]
fn compact_ranking_matches_the_legacy_oracle_up_to_tie_order() {
    let mut store = Store::open_in_memory().unwrap();
    fixture(&store);
    store.ensure_compact_vectors().unwrap();
    store.search_config_mut().compact_vectors = true;
    assert!(store.compact_vectors_active().unwrap());
    let mut checked_ties = false;
    for probe in 0..7_i64 {
        let query = embedding(probe);
        let full = store
            .legacy_scan_vectors(&query, usize::MAX, None, None)
            .unwrap();
        checked_ties |= full
            .windows(2)
            .any(|w| w[0].score.to_bits() == w[1].score.to_bits());
        for limit in [1, 3, 5, 10, 25, 42, 100] {
            let compact = store.vector_search(&query, limit, None).unwrap();
            let oracle = canonical_oracle(&store, &query, limit, |_| true);
            assert_eq!(
                signature(&compact),
                signature(&oracle),
                "probe {probe} limit {limit}"
            );
            // Scores are bit-identical position by position, ties included.
            let legacy = store
                .legacy_scan_vectors(&query, limit, None, None)
                .unwrap();
            let bits =
                |rows: &[VectorMatch]| rows.iter().map(|r| r.score.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&compact), bits(&legacy));
        }
        let keep = |id: i64| id % 3 == 0;
        let compact = store
            .vector_search_where(&query, 4, None, &mut |id| Ok(keep(id)))
            .unwrap();
        assert_eq!(
            signature(&compact),
            signature(&canonical_oracle(&store, &query, 4, keep))
        );
        // Temporal search never reads the mirror.
        let at = Some("2026-01-15");
        assert_eq!(
            signature(&store.vector_search(&query, 10, at).unwrap()),
            signature(&store.legacy_scan_vectors(&query, 10, at, None).unwrap())
        );
    }
    assert!(checked_ties, "the fixture must exercise equal scores");
}

#[test]
fn an_incomplete_mirror_is_never_read_and_is_rebuilt() {
    let mut store = Store::open_in_memory().unwrap();
    fixture(&store);
    store.ensure_compact_vectors().unwrap();
    store.search_config_mut().compact_vectors = true;
    store
        .conn
        .execute_batch("DROP TRIGGER vectors_current_ai")
        .unwrap();
    assert!(!store.compact_vectors_active().unwrap());
    // Written while the mirror cannot see it; search must still find it.
    insert(&store, 77, "unseen", &[1.0; 16], "2026-04-01", None);
    let hits = store.vector_search(&[1.0; 16], 1, None).unwrap();
    assert_eq!(hits[0].entity_id, 77);
    store.ensure_compact_vectors().unwrap();
    assert!(store.compact_vectors_active().unwrap());
    assert_eq!(mirror(&store), source(&store));
    assert_eq!(
        store.vector_search(&[1.0; 16], 1, None).unwrap()[0].entity_id,
        77
    );
}

#[test]
fn drop_is_a_complete_rollback() {
    let mut store = Store::open_in_memory().unwrap();
    fixture(&store);
    store.ensure_compact_vectors().unwrap();
    store.search_config_mut().compact_vectors = true;
    store.drop_compact_vectors().unwrap();
    let left: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'vectors_current%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    assert!(!store.compact_vectors_active().unwrap());
    // With the flag still on, search is exactly the legacy scan again.
    let query = embedding(4);
    assert_eq!(
        signature(&store.vector_search(&query, 15, None).unwrap()),
        signature(&store.legacy_scan_vectors(&query, 15, None, None).unwrap())
    );
    // Writes keep working, and dropping twice is harmless.
    store
        .embed_entity(500, "after", &embedding(1), "2026-07-01")
        .unwrap();
    store.drop_compact_vectors().unwrap();
}
