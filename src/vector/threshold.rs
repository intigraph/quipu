//! Ranked `(entity_id, score)` with a minimum score, for entity resolution.
//!
//! Resolution keeps only entities at or above its threshold and reads nothing
//! but their id and score. Asking [`vector_search`] for an oversampled top list
//! ranked every current vector, asked the caller's filter about far worse
//! entities and read a text row for each one it then dropped.
//!
//! **Exactness.** The ranking is ordered by score, so the rows at or above the
//! minimum are a prefix of it. Dropping the others before the sort, the filter
//! and the limit leaves the same entities, scores and tie order as dropping
//! them afterwards. The comparison is `score >= minimum` on the exact f64
//! score. The f32 pre-check in [`super::pruned`] only skips rows it proves to
//! be below the minimum.
//!
//! [`vector_search`]: super::KnowledgeVectorStore::vector_search
use super::{VectorMatch, compact, shared_ranking};
use crate::search_trace::{Phase, phase};
use crate::time::check_request_deadline;
use crate::{Result, Store};

/// Ranked `(entity_id, score)`, best first.
pub(super) type Scores = Vec<(i64, f64)>;

/// The scores of `matches` that reach `min_score`, in the given order.
pub(super) fn at_least(matches: &[VectorMatch], min_score: f64) -> Scores {
    matches
        .iter()
        .filter(|m| m.score >= min_score)
        .map(|m| (m.entity_id, m.score))
        .collect()
}

/// The first `limit` of `ranking` that `keep` admits, asking it in rank order
/// and only until the limit is reached.
pub(super) fn first_kept(
    ranking: &[(i64, f64)],
    limit: usize,
    keep: Option<&mut dyn FnMut(i64) -> Result<bool>>,
) -> Result<Scores> {
    let Some(keep) = keep else {
        return Ok(ranking.iter().take(limit).copied().collect());
    };
    let mut kept = Vec::with_capacity(limit.min(ranking.len()));
    for &(entity_id, score) in ranking {
        if kept.len() >= limit {
            break;
        }
        check_request_deadline()?;
        if keep(entity_id)? {
            kept.push((entity_id, score));
        }
    }
    Ok(kept)
}

impl Store {
    /// The current entities [`Store::scan_vectors`] would rank, without those
    /// below `min_score` and without reading their text.
    pub(super) fn scan_scores_at_least(
        &self,
        query: &[f32],
        limit: usize,
        min_score: f64,
        keep: Option<&mut dyn FnMut(i64) -> Result<bool>>,
    ) -> Result<Scores> {
        check_request_deadline()?;
        let compact = self.compact_vectors_active()?;
        let scan_trace = phase(Phase::Scan);
        let mut scored = match self.cached_scores_at_least(query, min_score)? {
            Some(scored) => scored,
            None => {
                let mut all = self.score_vector_rows(compact::current_sql(compact), query, None)?;
                all.retain(|(_, score)| *score >= min_score);
                all
            }
        };
        drop(scan_trace);
        check_request_deadline()?;
        let _sort_trace = phase(Phase::Sort);
        shared_ranking::order(&mut scored, compact);
        first_kept(&scored, limit, keep)
    }
}

#[cfg(test)]
#[path = "threshold_tests.rs"]
mod tests;
