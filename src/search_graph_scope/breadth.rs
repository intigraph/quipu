//! Whether a graph scope owns so much of the vector table that reading its
//! members first costs more than it saves.
//!
//! A scoped semantic search may read the scope's member ids so that it can
//! score only those entities' vectors. When the scope owns most current
//! vectors (ROOT on a deployed store: ~74%), the scan reads every row anyway
//! and nearly every top candidate is a member, so checking each candidate as
//! the walk reaches it costs a handful of index lookups. Reading every member
//! first cost 300-460ms warm and seconds cold on a 477k-vector store.
//!
//! The decision samples a fixed, evenly spaced set of current vector rows and
//! asks the same membership question the walk would ask. Member count is the
//! wrong signal: a scope with many unembedded subjects can have more members
//! than a quarter of the vectors while owning few of them, and walking such a
//! scope candidate by candidate meets mostly non-members (measured: a records
//! plane went from 0.8s to 2s that way). Neither path changes which entities
//! qualify: the per-candidate check is the predicate the member set answers.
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
    /// Forces the member-set path so tests can compare both paths' answers.
    pub(super) static FORCE_NARROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl GraphScope {
    /// The scope's current members, or `None` when the scope owns most
    /// current vectors and members should be checked per candidate instead.
    pub fn member_set(&self, store: &Store, at: Option<&str>) -> Result<Option<HashSet<i64>>> {
        #[cfg(test)]
        if FORCE_NARROW.with(std::cell::Cell::get) {
            return self.entities(store, at).map(Some);
        }
        if self.is_broad(store, at)? {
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
