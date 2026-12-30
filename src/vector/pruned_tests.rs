//! The pre-check never rejects a row that could rank, and does reject the rest.
use super::{Query, approximate_dot};
use crate::Store;
use crate::vector::{KnowledgeVectorStore, cosine_similarity};

/// Deterministic xorshift values in `[-scale, scale]`.
fn values(seed: &mut u64, dims: usize, scale: f32) -> Vec<f32> {
    (0..dims)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            #[allow(clippy::cast_precision_loss)]
            let unit = (*seed % 20_001) as f32 / 10_000.0 - 1.0;
            unit * scale
        })
        .collect()
}

/// A query whose k-th exact score is exactly `worst`.
fn full_query(values: &[f32], worst: f64) -> Query<'_> {
    let mut query = Query::new(values, 1, None);
    query.offer(worst, 0, 1);
    query
}

#[test]
fn a_row_scoring_at_or_above_the_kth_score_is_never_rejected() {
    let mut seed = 0x2545_F491_4F6C_DD1D;
    for dims in [1, 3, 16, 17, 384, 1024] {
        for scale in [1e-20, 1e-6, 1.0, 1e6, 1e18] {
            let query = values(&mut seed, dims, 1.0);
            for _ in 0..200 {
                let mut row = values(&mut seed, dims, scale);
                if seed % 3 == 0 {
                    // Nearly parallel rows score close to one another.
                    row = query.iter().map(|x| x * scale + row[0] * 1e-4).collect();
                }
                let exact = cosine_similarity(&query, &row);
                let row_norm = super::super::squared_norm(&row).sqrt();
                // Equal to the k-th score: a later equal row loses its tie, but
                // the pre-check must still not reject it on its own estimate.
                for worst in [exact, f64::from_bits(exact.to_bits().wrapping_sub(1))] {
                    if !worst.is_finite() {
                        continue;
                    }
                    assert!(
                        full_query(&query, worst).may_rank(&row, row_norm),
                        "dims {dims} scale {scale}: exact {exact} rejected at k-th {worst}"
                    );
                }
            }
        }
    }
}

#[test]
fn dissimilar_rows_are_rejected_and_degenerate_rows_are_scored() {
    let query = vec![1.0f32, 0.0, 0.0, 0.0];
    let opposite = [-1.0f32, 0.0, 0.0, 0.0];
    let norm = 1.0;
    assert!(!full_query(&query, 0.9).may_rank(&opposite, norm));
    assert!(full_query(&query, -1.0).may_rank(&opposite, norm));
    // A zero norm, a non-finite estimate and an unfilled top-k take the exact path.
    assert!(full_query(&query, 0.9).may_rank(&[0.0; 4], 0.0));
    let pair = [1.0f32, 1.0, 0.0, 0.0];
    let overflowing = [f32::MAX, f32::MAX, 0.0, 0.0];
    assert!(full_query(&pair, 0.9).may_rank(&overflowing, 5e38));
    assert!(Query::new(&query, 3, None).may_rank(&opposite, norm));
    // A zero limit keeps nothing, so nothing is scored.
    assert!(!Query::new(&query, 0, None).may_rank(&query, norm));
}

#[test]
fn approximate_dot_covers_every_lane_and_the_tail() {
    let a: Vec<f32> = (1..=37).map(|n| n as f32).collect();
    let b = vec![1.0f32; 37];
    assert_eq!(approximate_dot(&a, &b), (37 * 38 / 2) as f32);
    assert_eq!(approximate_dot(&[], &[]), 0.0);
}

/// Wide vectors with near-duplicate and exactly duplicated rows: the pruned
/// batch matches one unpruned exact search per query, on both batch paths.
#[test]
fn pruned_batches_match_exact_single_searches_on_both_paths() {
    let mut store = Store::open_in_memory().unwrap();
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    let dims = 64;
    let base = values(&mut seed, dims, 1.0);
    let mut stored: Vec<Vec<f32>> = Vec::new();
    for id in 1..=600_i64 {
        let v = match id % 9 {
            0 => stored[usize::try_from(id / 3).unwrap()].clone(),
            1 => base.iter().map(|x| x + 1e-7 * (id as f32)).collect(),
            2 => vec![0.0; dims],
            _ => values(&mut seed, dims, 1.0),
        };
        store
            .embed_entity(id, &format!("e{id}"), &v, "2026-01-01T00:00:00Z")
            .unwrap();
        stored.push(v);
    }
    let queries = [
        base.clone(),
        stored[40].clone(),
        values(&mut seed, dims, 1.0),
    ];
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    let signature = |rows: &[crate::vector::VectorMatch]| -> Vec<(i64, u64)> {
        rows.iter()
            .map(|m| (m.entity_id, m.score.to_bits()))
            .collect()
    };
    for shared_copy in [false, true] {
        for limit in [1, 5, 30, 90, 700] {
            store.search_config_mut().shared_vector_copy = shared_copy;
            let batch = store.vector_search_batch(&refs, limit, None).unwrap();
            store.search_config_mut().shared_vector_copy = false;
            for (query, got) in refs.iter().zip(&batch) {
                let want = store.vector_search(query, limit, None).unwrap();
                assert_eq!(
                    signature(got),
                    signature(&want),
                    "shared copy {shared_copy}, limit {limit}"
                );
            }
        }
    }
}
