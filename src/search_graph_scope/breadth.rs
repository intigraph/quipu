//! SQLite needs exact membership before scoring, even for a broad graph.
//! For backends that filter ranked candidates instead, a deterministic
//! sample estimates whether individual probes will be cheaper than loading
//! the whole set. Unembedded subjects do not contribute to that estimate.
use std::collections::HashSet;

use crate::{Result, Store};

use super::GraphScope;

/// Evenly spaced current vector rows inspected for one estimate.
pub(crate) const BREADTH_SAMPLES: i64 = 128;

/// Members above 1/`BROAD_DIVISOR` of the vectors make a scope broad. It
/// matches the point where the member-bounded vector scan falls back to the
/// sequential scan.
pub(crate) const BROAD_DIVISOR: usize = 4;

#[cfg(test)]
thread_local! {
    /// Forces the candidate walk so tests can compare both paths' answers.
    pub(super) static FORCE_LAZY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl GraphScope {
    /// The scope's current members, or `None` when the scope owns most
    /// current vectors and members should be checked per candidate instead.
    pub fn member_set(&self, store: &Store, at: Option<&str>) -> Result<Option<HashSet<i64>>> {
        #[cfg(test)]
        if FORCE_LAZY.with(std::cell::Cell::get) {
            return Ok(None);
        }
        if !store.has_sqlite_vector_backend() && self.is_broad(store, at)? {
            return Ok(None);
        }
        self.entities(store, at).map(Some)
    }

    /// True when the sampled share of current vector rows that belong to this
    /// scope is above 1/`BROAD_DIVISOR`.
    ///
    /// The sample is deterministic: the same store state picks the same rows,
    /// so a query's plan does not change between identical requests.
    pub(crate) fn is_broad(&self, store: &Store, at: Option<&str>) -> Result<bool> {
        let _trace = crate::search_trace::phase(crate::search_trace::Phase::GraphMembership);
        // Two ordered index seeks: MIN/MAX under this WHERE visits every
        // current row instead.
        let bounds: Option<(i64, i64)> = store.conn.query_row(
            "SELECT (SELECT rowid FROM vectors WHERE valid_to IS NULL ORDER BY rowid LIMIT 1), \
                    (SELECT rowid FROM vectors WHERE valid_to IS NULL ORDER BY rowid DESC LIMIT 1)",
            [],
            |r| Ok(r.get::<_, Option<i64>>(0)?.zip(r.get::<_, Option<i64>>(1)?)),
        )?;
        let Some((low, high)) = bounds else {
            return Ok(false);
        };
        let mut next = store.conn.prepare_cached(
            "SELECT rowid, entity_id FROM vectors \
             WHERE rowid >= ?1 AND valid_to IS NULL ORDER BY rowid LIMIT 1",
        )?;
        let span = high - low;
        let mut seen = 0usize;
        let mut members = 0usize;
        let mut last = None;
        for step in 0..BREADTH_SAMPLES {
            let target = low + span * step / BREADTH_SAMPLES.max(1);
            let row: Option<(i64, i64)> = next
                .query_row([target], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e),
                })?;
            let Some((rowid, entity)) = row else {
                break;
            };
            // Sparse rowids can land several targets on the same row; count
            // each row once so a gap does not weight one entity repeatedly.
            if last == Some(rowid) {
                continue;
            }
            last = Some(rowid);
            seen += 1;
            if self.contains(store, entity, at)? {
                members += 1;
            }
        }
        Ok(members.saturating_mul(BROAD_DIVISOR) > seen)
    }
}

#[cfg(test)]
#[path = "breadth_tests.rs"]
mod tests;
