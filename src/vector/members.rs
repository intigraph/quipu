//! Scoped semantic search over a known member set, without a whole-store scan.
//!
//! A graph-scoped search used to score every current vector in the store and
//! only then drop the ones outside the graph, so a small plane paid for the
//! whole store. When the caller already holds the graph's member ids, the
//! current rows of just those entities are read through `idx_vectors_current`
//! instead, and the cost follows the plane's size. When another graph of the
//! same request ranks every vector first, the plane walks that ranking.
//!
//! The ranking is unchanged: survivors are put back in table (`rowid`) order,
//! which is the order the full scan visits them, before the same stable
//! score sort and the same `keep` walk. With the compact mirror active,
//! equal scores instead retain its entity-id tie order.
use std::collections::HashSet;

use rusqlite::params;

use super::shared_ranking::Probe;
use super::{VectorMatch, scoring, squared_norm};
use crate::{Error, Result, Store};

/// Probe members one by one only while they are at most 1/`PROBE_DIVISOR` of
/// the current vectors. A probe costs about three sequential-scan rows
/// (60k x 384-dim, release: 600 members 2ms vs 36ms full, 30k members 51ms vs
/// 36ms), so past a quarter the sequential scan is cheaper.
const PROBE_DIVISOR: usize = 4;

#[cfg(test)]
thread_local! {
    /// Vector rows decoded and scored on this thread (cost regression tests).
    pub(super) static ROWS_SCORED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[inline]
pub(super) fn count_scored() {
    count_scored_rows(1);
}

/// Count rows scored on other threads against this (the calling) thread.
#[inline]
pub(super) fn count_scored_rows(_rows: usize) {
    #[cfg(test)]
    ROWS_SCORED.with(|c| c.set(c.get() + _rows));
}

impl Store {
    // The valid_to index also finds current rows, but getting entity_id from
    // it requires visiting the wide vectors table once per row. Older read-only
    // stores may predate the partial index and cannot install it on open.
    pub(super) fn has_current_vector_index(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
             WHERE type='index' AND name='idx_vectors_current' AND tbl_name='vectors')",
            [],
            |row| row.get(0),
        )?)
    }

    fn current_owner_sql(&self) -> Result<&'static str> {
        Ok(if self.has_current_vector_index()? {
            "SELECT entity_id FROM vectors INDEXED BY idx_vectors_current WHERE valid_to IS NULL"
        } else {
            "SELECT entity_id FROM vectors WHERE valid_to IS NULL"
        })
    }

    fn member_rows_sql(&self) -> Result<&'static str> {
        Ok(if self.has_current_vector_index()? {
            "SELECT rowid FROM vectors INDEXED BY idx_vectors_current \
             WHERE entity_id = ?1 AND valid_to IS NULL"
        } else {
            "SELECT rowid FROM vectors WHERE entity_id = ?1 AND valid_to IS NULL"
        })
    }

    pub(super) fn scan_members(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        members: &HashSet<i64>,
        keep: &mut dyn FnMut(i64) -> Result<bool>,
    ) -> Result<Vec<VectorMatch>> {
        let mut both = |id: i64| -> Result<bool> { Ok(members.contains(&id) && keep(id)?) };
        // As-of scans keep the full-scan path: its multi-index visiting order
        // is the tie-break the ranking oracle depends on.
        if valid_at.is_some() {
            return self.scan_vectors(query, limit, valid_at, Some(&mut both));
        }
        self.ensure_vector_history_at(None)?;
        crate::time::check_request_deadline()?;
        // Only establish whether enough vectors exist to justify probes.
        // Counting the entire index makes even a one-member plane pay for
        // every current vector before its bounded scan can start.
        let needed = i64::try_from(members.len().saturating_mul(PROBE_DIVISOR)).unwrap_or(i64::MAX);
        let total: i64 = self.conn.query_row(
            "SELECT count(*) FROM (SELECT 1 FROM vectors WHERE valid_to IS NULL LIMIT ?1)",
            [needed],
            |r| r.get(0),
        )?;
        let total = usize::try_from(total).unwrap_or(0);
        // A graph can contain many subjects without embeddings. Only its
        // current vector owners determine whether probing beats a full scan.
        // Read identities (no blobs) only when the member count is too large
        // to decide directly; small planes retain their bounded seeks.
        let embedded;
        let members = if members.len().saturating_mul(PROBE_DIVISOR) > total {
            let mut stmt = self.conn.prepare_cached(self.current_owner_sql()?)?;
            let mut rows = stmt.query([])?;
            let mut found = HashSet::new();
            let mut seen = 0usize;
            while let Some(row) = rows.next()? {
                if seen.is_multiple_of(1024) {
                    crate::time::check_request_deadline()?;
                }
                seen += 1;
                let entity = row.get::<_, i64>(0)?;
                if members.contains(&entity)
                    && found.insert(entity)
                    && found.len() > total / PROBE_DIVISOR
                {
                    break;
                }
            }
            embedded = found;
            if embedded.len().saturating_mul(PROBE_DIVISOR) > total {
                return self.scan_vectors(query, limit, valid_at, Some(&mut both));
            }
            &embedded
        } else {
            members
        };
        let scan_trace = crate::search_trace::phase(crate::search_trace::Phase::Scan);
        // Another graph of this request may finish ranking every vector while
        // these rows are read, one disk seek each when the file is cold. The
        // walk over that ranking gives the same answer, so stop reading then.
        let Some(mut scored) = self.score_members(query, members)? else {
            drop(scan_trace);
            return self.scan_vectors(query, limit, None, Some(&mut both));
        };
        drop(scan_trace);
        let sort_trace = crate::search_trace::phase(crate::search_trace::Phase::Sort);
        if self.compact_vectors_active()? {
            scored.sort_by(|a, b| {
                b.2.partial_cmp(&a.2)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.1.cmp(&b.1))
            });
        } else {
            scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        }
        let mut kept = Vec::with_capacity(limit.min(scored.len()));
        for (_, entity_id, score) in scored {
            if kept.len() >= limit {
                break;
            }
            if keep(entity_id)? {
                kept.push((entity_id, score));
            }
        }
        drop(sort_trace);
        let _metadata_trace = crate::search_trace::phase(crate::search_trace::Phase::Metadata);
        self.fetch_vector_matches(kept, None)
    }

    /// `(rowid, entity_id, score)` for the members' current rows, in `rowid`
    /// order. `None` once this request has a ranking of every vector.
    ///
    /// The index gives the rows' places first, so the wide table is read in
    /// file order rather than in the set's arbitrary order.
    fn score_members(
        &self,
        query: &[f32],
        members: &HashSet<i64>,
    ) -> Result<Option<Vec<(i64, i64, f64)>>> {
        let ranked = self.shared_ranking_probe(query)?;
        let checkpoint = |seq: usize| -> Result<bool> {
            if !seq.is_multiple_of(64) {
                return Ok(false);
            }
            crate::time::check_request_deadline()?;
            Ok(ranked.as_ref().is_some_and(Probe::ready))
        };
        let mut entities: Vec<i64> = members.iter().copied().collect();
        entities.sort_unstable();
        let mut stmt = self.conn.prepare_cached(self.member_rows_sql()?)?;
        let mut places: Vec<i64> = Vec::with_capacity(entities.len());
        for (seq, &entity_id) in entities.iter().enumerate() {
            if checkpoint(seq)? {
                return Ok(None);
            }
            let mut rows = stmt.query(params![entity_id])?;
            while let Some(row) = rows.next()? {
                places.push(row.get(0)?);
            }
        }
        places.sort_unstable();
        // Outside a snapshot a row can be closed, and its rowid reused, between
        // the two reads. Check again that it is a member's current row.
        let mut stmt = self.conn.prepare_cached(
            "SELECT entity_id, embedding FROM vectors WHERE rowid = ?1 AND valid_to IS NULL",
        )?;
        let query_norm = squared_norm(query).sqrt();
        let mut scored = Vec::with_capacity(places.len());
        for (seq, &rowid) in places.iter().enumerate() {
            if checkpoint(seq)? {
                return Ok(None);
            }
            let mut rows = stmt.query(params![rowid])?;
            let Some(row) = rows.next()? else {
                continue;
            };
            let entity_id: i64 = row.get(0)?;
            if !members.contains(&entity_id) {
                continue;
            }
            let value = row.get_ref(1)?;
            let blob = value.as_blob().map_err(|_| {
                rusqlite::Error::InvalidColumnType(1, "embedding".into(), value.data_type())
            })?;
            let dimensions = blob.len() / 4;
            if dimensions != 0 && dimensions != query.len() {
                return Err(Error::Store(format!(
                    "embedding dimension mismatch: query has {} dims but the stored \
                     vector for entity {} has {} — re-embed after changing the \
                     embedding model/dimension",
                    query.len(),
                    entity_id,
                    dimensions
                )));
            }
            count_scored();
            scored.push((
                rowid,
                entity_id,
                scoring::cosine_bytes(query, blob, query_norm),
            ));
        }
        Ok(Some(scored))
    }
}

#[cfg(test)]
#[path = "members_tests.rs"]
mod tests;
