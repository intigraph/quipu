//! Scoring split across threads is bit-identical to one thread, in row order.
use super::SCORE_THREADS;
use crate::Store;
use crate::vector::KnowledgeVectorStore;

const DIM: usize = 12;

fn vector(seed: usize) -> Vec<f32> {
    (0..DIM)
        .map(|i| ((seed * 7 + i) as f32 * 0.37).sin())
        .collect()
}

fn scores_with(store: &Store, threads: usize, query: &[f32]) -> Vec<(i64, u64)> {
    SCORE_THREADS.with(|c| c.set(Some(threads)));
    let scores = store.cached_current_scores(query).unwrap().unwrap();
    SCORE_THREADS.with(|c| c.set(None));
    scores.iter().map(|(id, s)| (*id, s.to_bits())).collect()
}

#[test]
fn split_scoring_matches_one_thread_with_dead_rows_and_a_tail() {
    let store = Store::open_in_memory().unwrap();
    let mut ids = Vec::new();
    // 203 rows: not a multiple of the 8-row block, and repeats tie scores.
    for n in 0..203 {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .embed_entity(id, &format!("e{n}"), &vector(n % 5), "2026-01-01")
            .unwrap();
        ids.push(id);
    }
    let query = vector(3);
    let serial = scores_with(&store, 1, &query);
    assert_eq!(serial.len(), 203);
    for threads in [2, 3, 7, 64, 500] {
        assert_eq!(scores_with(&store, threads, &query), serial, "{threads}");
    }
    // Close a few rows so the copy holds dead slots in several ranges.
    for id in ids.iter().step_by(17) {
        store.close_embedding(*id, "2026-02-01").unwrap();
    }
    let serial = scores_with(&store, 1, &query);
    assert_eq!(serial.len(), 203 - ids.iter().step_by(17).count());
    for threads in [2, 5, 13] {
        assert_eq!(scores_with(&store, threads, &query), serial, "{threads}");
    }
    // The full search ranks the same way on either path.
    SCORE_THREADS.with(|c| c.set(Some(4)));
    let split = store.vector_search(&query, 20, None).unwrap();
    SCORE_THREADS.with(|c| c.set(Some(1)));
    let one = store.vector_search(&query, 20, None).unwrap();
    SCORE_THREADS.with(|c| c.set(None));
    let key = |rows: &[crate::vector::VectorMatch]| -> Vec<(i64, u64)> {
        rows.iter()
            .map(|m| (m.entity_id, m.score.to_bits()))
            .collect()
    };
    assert_eq!(key(&split), key(&one));
}

#[test]
fn split_scoring_counts_every_scored_row_on_the_caller() {
    let store = Store::open_in_memory().unwrap();
    for n in 0..40 {
        let id = store.intern(&format!("urn:e:{n}")).unwrap();
        store
            .embed_entity(id, "t", &vector(n), "2026-01-01")
            .unwrap();
    }
    let _ = scores_with(&store, 1, &vector(1));
    crate::vector::members::ROWS_SCORED.with(|c| c.set(0));
    let _ = scores_with(&store, 4, &vector(1));
    assert_eq!(
        crate::vector::members::ROWS_SCORED.with(std::cell::Cell::get),
        40
    );
}

#[test]
fn small_stores_score_on_the_calling_thread() {
    assert_eq!(super::thread_count(0), 1);
    assert_eq!(super::thread_count(super::PARALLEL_MIN_ROWS - 1), 1);
    assert!(super::thread_count(10 * super::PARALLEL_MIN_ROWS) <= super::MAX_THREADS);
}
