//! A minimum score applied inside the search selects exactly what filtering
//! the finished search selects, on every scoring path.
use super::super::current_cache::SCORE_THREADS;
use super::super::probe_sql::TEXT_ROWS;
use crate::time::{Deadline, set_request_deadline};
use crate::vector::KnowledgeVectorStore;
use crate::{Error, Result, Store};

const DIMS: usize = 24;

fn values(seed: &mut u64) -> Vec<f32> {
    (0..DIMS)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed % 20_001) as f32 / 10_000.0 - 1.0
        })
        .collect()
}

/// Near rows, exact duplicates, zero vectors, closed rows and unrelated rows.
fn store() -> (Store, Vec<Vec<f32>>) {
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    let store = Store::open_in_memory().unwrap();
    let base = values(&mut seed);
    let mut stored: Vec<Vec<f32>> = Vec::new();
    store.conn.execute_batch("BEGIN").unwrap();
    for id in 1..=300_i64 {
        let row = match id % 7 {
            0 => stored[usize::try_from(id / 2).unwrap()].clone(),
            1 | 2 => {
                let noise = values(&mut seed);
                let part = (id % 50) as f32 / 40.0;
                base.iter().zip(noise).map(|(b, n)| b + part * n).collect()
            }
            3 if id % 2 == 0 => vec![0.0; DIMS],
            _ => values(&mut seed),
        };
        // Descending ids, so scan order and entity order differ.
        store
            .embed_entity(1000 - id, &format!("e{id}"), &row, "2026-01-01")
            .unwrap();
        stored.push(row);
    }
    for id in (700..1000).step_by(41) {
        store.close_embedding(id, "2026-02-01").unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
    let queries = vec![base, stored[70].clone(), values(&mut seed), vec![0.0; DIMS]];
    (store, queries)
}

fn bits(scores: &[(i64, f64)]) -> Vec<(i64, u64)> {
    scores.iter().map(|(id, s)| (*id, s.to_bits())).collect()
}

/// Search in full, then drop what is below `floor`.
fn filtered(
    store: &Store,
    query: &[f32],
    limit: usize,
    floor: f64,
    keep: Option<&mut dyn FnMut(i64) -> Result<bool>>,
) -> Vec<(i64, u64)> {
    let found = match keep {
        Some(keep) => store.vector_search_where(query, limit, None, keep),
        None => store.vector_search(query, limit, None),
    };
    found
        .unwrap()
        .iter()
        .filter(|m| m.score >= floor)
        .map(|m| (m.entity_id, m.score.to_bits()))
        .collect()
}

#[test]
fn a_minimum_inside_the_search_equals_a_filter_after_it() {
    let (mut store, queries) = store();
    store.ensure_compact_vectors().unwrap();
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    // An exact stored score as the floor: that row must stay.
    let ranked = store.vector_search(&queries[0], 60, None).unwrap();
    let exact = ranked[40].score;
    let floors = [
        f64::NEG_INFINITY,
        -0.2,
        0.0,
        0.5,
        0.85,
        0.92,
        exact,
        f64::from_bits(exact.to_bits() + 1),
        1.0,
        f64::INFINITY,
        f64::NAN,
    ];
    let mut found = 0;
    for (copy, compact, threads) in [
        (true, false, 1),
        (true, false, 5),
        (true, true, 3),
        (false, false, 1),
        (false, true, 1),
    ] {
        store.search_config_mut().shared_vector_copy = copy;
        store.search_config_mut().compact_vectors = compact;
        SCORE_THREADS.with(|c| c.set(Some(threads)));
        for floor in floors {
            for limit in [0, 1, 30, 500] {
                let case = format!("copy {copy} compact {compact} floor {floor} limit {limit}");
                let batch = store
                    .vector_scores_at_least_batch(&refs, limit, floor)
                    .unwrap();
                let full = store.vector_search_batch(&refs, limit, None).unwrap();
                for ((query, batched), full) in refs.iter().zip(&batch).zip(&full) {
                    let full: Vec<_> = full
                        .iter()
                        .filter(|m| m.score >= floor)
                        .map(|m| (m.entity_id, m.score.to_bits()))
                        .collect();
                    assert_eq!(bits(batched), full, "batch, {case}");
                    let one = store
                        .vector_scores_at_least(query, limit, floor, None)
                        .unwrap();
                    let want = filtered(&store, query, limit, floor, None);
                    assert_eq!(bits(&one), want, "single, {case}");
                    // The mirror orders single-search ties by entity instead.
                    if !compact {
                        assert_eq!(bits(batched), want, "batch as single, {case}");
                    }
                    let mut odd = |id: i64| Ok(id % 3 != 0);
                    let kept = store
                        .vector_scores_at_least(query, limit, floor, Some(&mut odd))
                        .unwrap();
                    let want = filtered(&store, query, limit, floor, Some(&mut odd));
                    assert_eq!(bits(&kept), want, "kept, {case}");
                    found += kept.len();
                }
            }
        }
        SCORE_THREADS.with(|c| c.set(None));
    }
    assert!(found > 1000, "the cases must select rows");
}

#[test]
fn the_filter_is_asked_only_about_rows_that_reach_the_minimum() {
    let (store, queries) = store();
    let above = filtered(&store, &queries[0], 1000, 0.85, None).len();
    assert!(above > 10);
    let mut asked = 0;
    let none = store
        .vector_scores_at_least(
            &queries[0],
            1000,
            0.85,
            Some(&mut |_| {
                asked += 1;
                Ok(false)
            }),
        )
        .unwrap();
    assert!(none.is_empty());
    assert_eq!(asked, above);
}

#[test]
fn no_text_is_read_for_scores() {
    let (mut store, queries) = store();
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    for copy in [true, false] {
        store.search_config_mut().shared_vector_copy = copy;
        TEXT_ROWS.with(|c| c.set(0));
        for floor in [0.0, 1.1] {
            let mut all = |_| Ok(true);
            store
                .vector_scores_at_least(refs[0], 30, floor, Some(&mut all))
                .unwrap();
            store
                .vector_scores_at_least_batch(&refs, 30, floor)
                .unwrap();
        }
        assert_eq!(TEXT_ROWS.with(std::cell::Cell::get), 0);
        store.vector_search(refs[0], 30, None).unwrap();
        assert_eq!(
            TEXT_ROWS.with(std::cell::Cell::get),
            30,
            "the counter counts"
        );
    }
}

#[test]
fn a_wrong_dimension_and_a_spent_deadline_still_end_the_search() {
    let (mut store, queries) = store();
    let wrong = vec![1.0f32; DIMS + 1];
    for copy in [true, false] {
        store.search_config_mut().shared_vector_copy = copy;
        // Nothing can reach this minimum; the refusal must not depend on it.
        for floor in [0.0, 2.0] {
            let want = store.vector_search(&wrong, 3, None).unwrap_err();
            assert!(want.to_string().contains("dimension mismatch"));
            let one = store.vector_scores_at_least(&wrong, 3, floor, None);
            assert_eq!(one.unwrap_err().to_string(), want.to_string());
            let batch = store.vector_scores_at_least_batch(&[&wrong], 3, floor);
            assert_eq!(batch.unwrap_err().to_string(), want.to_string());

            let _spent = set_request_deadline(Some(Deadline::after_millis(0)));
            let one = store.vector_scores_at_least(&queries[0], 3, floor, None);
            assert!(matches!(one, Err(Error::RequestTimeout { .. })));
            let batch = store.vector_scores_at_least_batch(&[&queries[0]], 3, floor);
            assert!(matches!(batch, Err(Error::RequestTimeout { .. })));
        }
    }
}

#[test]
fn a_deadline_that_ends_during_the_filter_walk_stops_it() {
    let (store, queries) = store();
    let _deadline = set_request_deadline(Some(Deadline::after_millis(2000)));
    let mut asked = 0;
    let walk = store.vector_scores_at_least(
        &queries[0],
        1000,
        0.0,
        Some(&mut |_| {
            asked += 1;
            std::thread::sleep(std::time::Duration::from_millis(2100));
            Ok(true)
        }),
    );
    assert!(matches!(walk, Err(Error::RequestTimeout { .. })));
    assert_eq!(asked, 1);
}

/// Forwards only the required methods, so every search default applies.
struct Plain<'a>(&'a Store);

impl KnowledgeVectorStore for Plain<'_> {
    fn embed_entity(&self, id: i64, text: &str, v: &[f32], from: &str) -> Result<()> {
        self.0.embed_entity(id, text, v, from)
    }
    fn close_embedding(&self, id: i64, to: &str) -> Result<()> {
        self.0.close_embedding(id, to)
    }
    fn vector_search(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<crate::vector::VectorMatch>> {
        self.0.vector_search(query, limit, valid_at)
    }
    fn vector_count(&self) -> Result<usize> {
        self.0.vector_count()
    }
}

#[test]
fn other_backends_filter_their_normal_search() {
    let (store, queries) = store();
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    let plain = Plain(&store);
    for limit in [1, 30] {
        let batch = plain
            .vector_scores_at_least_batch(&refs, limit, 0.85)
            .unwrap();
        for (query, batched) in refs.iter().zip(&batch) {
            let want = filtered(&store, query, limit, 0.85, None);
            assert_eq!(bits(batched), want);
            let one = plain
                .vector_scores_at_least(query, limit, 0.85, None)
                .unwrap();
            assert_eq!(bits(&one), want);
        }
        let mut odd = |id: i64| Ok(id % 3 != 0);
        let old: Vec<_> = plain
            .vector_search_where(refs[0], limit, None, &mut odd)
            .unwrap()
            .iter()
            .filter(|m| m.score >= 0.85)
            .map(|m| (m.entity_id, m.score.to_bits()))
            .collect();
        let new = plain
            .vector_scores_at_least(refs[0], limit, 0.85, Some(&mut odd))
            .unwrap();
        assert!(!old.is_empty());
        assert_eq!(bits(&new), old);
    }
}
