//! Shared in-memory copy of the current vectors for the full-store scan.
//!
//! A semantic search over the whole store read every current embedding from
//! `SQLite` on every request. On a production-size copy that is 477k rows of
//! 384 dimensions, about 730 MB: 0.26 s warm and over 6 s from a cold page
//! cache, before any scoring. This module keeps one copy per database in
//! process memory, shared by every connection to it, and checks it on every
//! search against the current rows' identities. Those come from a scan of
//! `idx_vectors_current`, about 30 ms on the same copy.
//!
//! **Exactness.** Rows are kept in `rowid` order, which is the order the `SQL`
//! scan visits them, and each score uses the same f64 operations in the same
//! order as `scoring::cosine_bytes`. Scores and tie-breaks are bit-identical.
//!
//! **Identity.** A row is `(rowid, entity_id, valid_from)`. Writers never
//! change a row's entity or embedding after insert; they set `valid_to` or
//! delete the row, and a new embedding is a new row. A new current row whose
//! `rowid` is not above every `rowid` seen before (a reused `rowid`) forces a
//! full rebuild, as does any mismatch. A persistent SQLite epoch also changes
//! on deletion, byte/key updates and inserts at or below the persistent high
//! water mark, detecting reuse even when all three identity fields are equal.
//!
//! **Consistency.** The copy changes only from a connection with no open
//! transaction, inside a read transaction, so it never holds uncommitted rows.
//! A connection inside a transaction may use the copy when it matches exactly,
//! and otherwise scans `SQLite`. Locks are only tried, never awaited: a search
//! that finds the copy busy scans `SQLite` as before.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use rusqlite::{Connection, OptionalExtension, params};

use super::{members, squared_norm};
use crate::{Error, Result, Store};

/// Databases with a copy at once. A server opens one; parallel tests open many.
const MAX_DATABASES: usize = if cfg!(test) { 256 } else { 4 };
/// Rows scored together. Each row keeps its own sequential f64 sum, so the
/// interleaving changes no result; it only hides the add latency.
const BLOCK: usize = 8;

type Key = (String, String);
type Slot = Arc<RwLock<Option<Snapshot>>>;
/// Mutation epoch and schema cookie, both read from the search's SQL snapshot.
type Version = (i64, i64);
/// One query's `(entity_id, score)` survivors, best first.
type RankedScores = Vec<(i64, f64)>;

static CACHES: Mutex<Vec<(Key, Slot)>> = Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// Full rebuilds of a copy on this thread (cost regression tests).
    pub(super) static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowIdentity {
    rowid: i64,
    entity_id: i64,
    since: u64,
}

fn since_hash(valid_from: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    valid_from.hash(&mut hasher);
    hasher.finish()
}

#[derive(Default)]
struct Snapshot {
    epoch: Version,
    /// False when a row's blob is not `dims` whole f32s: scan `SQLite` instead.
    usable: bool,
    dims: usize,
    rows: Vec<RowIdentity>,
    live: Vec<bool>,
    /// Square root of each row's f64 squared norm.
    norms: Vec<f64>,
    data: Vec<f32>,
    dead: usize,
    high_water: i64,
}

impl Snapshot {
    fn matches(&self, current: &[RowIdentity]) -> bool {
        self.rows.len() - self.dead == current.len()
            && self
                .rows
                .iter()
                .zip(&self.live)
                .filter(|(_, live)| **live)
                .map(|(row, _)| row)
                .eq(current.iter())
    }

    /// Append a row. A blob that is not `dims` whole f32s marks the copy
    /// unusable; identities are still kept so it is not rebuilt per search.
    fn push(&mut self, row: RowIdentity, blob: &[u8]) {
        if self.usable {
            if self.rows.is_empty() {
                self.dims = blob.len() / 4;
            }
            if blob.is_empty() || !blob.len().is_multiple_of(4) || blob.len() / 4 != self.dims {
                self.usable = false;
                self.data = Vec::new();
                self.norms = Vec::new();
            } else {
                let start = self.data.len();
                let (chunks, _) = blob.as_chunks::<4>();
                self.data
                    .extend(chunks.iter().map(|chunk| f32::from_le_bytes(*chunk)));
                self.norms.push(squared_norm(&self.data[start..]).sqrt());
            }
        }
        self.rows.push(row);
        self.live.push(true);
        self.high_water = self.high_water.max(row.rowid);
    }

    fn build(conn: &Connection, compact: bool, epoch: Version) -> Result<Self> {
        #[cfg(test)]
        BUILDS.with(|c| c.set(c.get() + 1));
        let mut snapshot = Self {
            epoch,
            usable: true,
            ..Self::default()
        };
        // Keep authoritative identities even when the blobs come from the mirror.
        let sql = if compact {
            "SELECT v.rowid, v.entity_id, v.valid_from, c.embedding FROM vectors v \
             INDEXED BY idx_vectors_current JOIN vectors_current c \
             ON c.entity_id = v.entity_id AND c.valid_from = v.valid_from \
             WHERE v.valid_to IS NULL ORDER BY v.rowid"
        } else {
            "SELECT rowid, entity_id, valid_from, embedding FROM vectors \
             WHERE valid_to IS NULL ORDER BY rowid"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let identity = RowIdentity {
                rowid: row.get(0)?,
                entity_id: row.get(1)?,
                since: since_hash(row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?),
            };
            let blob = row.get_ref(3)?.as_blob().unwrap_or_default();
            snapshot.push(identity, blob);
        }
        Ok(snapshot)
    }

    fn kill(&mut self, index: usize) {
        if self.live[index] {
            self.live[index] = false;
            self.dead += 1;
        }
    }

    /// Bring the copy to `current` in place. `false` means rebuild it.
    fn refresh(&mut self, conn: &Connection, current: &[RowIdentity]) -> Result<bool> {
        if !self.usable || self.rows.is_empty() {
            return Ok(false);
        }
        let mut appended = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < self.rows.len() || j < current.len() {
            match (self.rows.get(i), current.get(j)) {
                (Some(slot), Some(row)) if slot.rowid == row.rowid => {
                    if slot != row {
                        return Ok(false);
                    }
                    if !self.live[i] {
                        self.live[i] = true;
                        self.dead -= 1;
                    }
                    i += 1;
                    j += 1;
                }
                (Some(slot), Some(row)) if slot.rowid < row.rowid => {
                    self.kill(i);
                    i += 1;
                }
                (Some(_), None) => {
                    self.kill(i);
                    i += 1;
                }
                (_, Some(row)) => {
                    if row.rowid <= self.high_water {
                        return Ok(false);
                    }
                    appended.push(*row);
                    j += 1;
                }
                (None, None) => break,
            }
        }
        let mut stmt = conn.prepare_cached("SELECT embedding FROM vectors WHERE rowid = ?1")?;
        for row in appended {
            let blob: Option<Vec<u8>> = stmt
                .query_row(params![row.rowid], |r| r.get(0))
                .optional()?;
            self.push(row, &blob.unwrap_or_default());
            if !self.usable {
                return Ok(false);
            }
        }
        if self.dead * 4 > self.rows.len() {
            self.compact();
        }
        Ok(true)
    }

    fn compact(&mut self) {
        let dims = self.dims;
        let mut kept = 0;
        for index in 0..self.rows.len() {
            if !self.live[index] {
                continue;
            }
            if kept != index {
                self.rows[kept] = self.rows[index];
                self.norms[kept] = self.norms[index];
                self.data
                    .copy_within(index * dims..(index + 1) * dims, kept * dims);
            }
            kept += 1;
        }
        self.rows.truncate(kept);
        self.norms.truncate(kept);
        self.data.truncate(kept * dims);
        self.live = vec![true; kept];
        self.dead = 0;
    }

    /// Every live row's `(entity_id, score)`, in `rowid` order.
    fn score(&self, query: &[f32]) -> Result<Option<Vec<(i64, f64)>>> {
        let mut out = Vec::with_capacity(self.rows.len() - self.dead);
        Ok(self
            .score_each(query, |entity_id, score| out.push((entity_id, score)))?
            .then_some(out))
    }

    /// Visit every live row's `(entity_id, score)` in `rowid` order.
    /// `false` means the copy is unusable and the caller scans `SQLite`.
    fn score_each(&self, query: &[f32], mut visit: impl FnMut(i64, f64)) -> Result<bool> {
        if !self.usable {
            return Ok(false);
        }
        let Some(first) = self.rows.iter().zip(&self.live).find(|(_, l)| **l) else {
            return Ok(true);
        };
        if self.dims != query.len() {
            return Err(Error::Store(format!(
                "embedding dimension mismatch: query has {} dims but the stored \
                 vector for entity {} has {} — re-embed after changing the \
                 embedding model/dimension",
                query.len(),
                first.0.entity_id,
                self.dims
            )));
        }
        let dims = self.dims;
        let query64: Vec<f64> = query.iter().map(|x| f64::from(*x)).collect();
        let query_norm = squared_norm(query).sqrt();
        let finish = |dot: f64, norm: f64| {
            let denominator = query_norm * norm;
            if denominator == 0.0 {
                0.0
            } else {
                dot / denominator
            }
        };
        for (block_index, block) in self.data.chunks(dims * BLOCK).enumerate() {
            if block_index.is_multiple_of(256) {
                crate::time::check_request_deadline()?;
            }
            let base = block_index * BLOCK;
            let mut dots = [0.0f64; BLOCK];
            if block.len() == dims * BLOCK {
                let rows: [&[f32]; BLOCK] =
                    std::array::from_fn(|r| &block[r * dims..(r + 1) * dims]);
                for (d, x) in query64.iter().enumerate() {
                    for (dot, row) in dots.iter_mut().zip(&rows) {
                        *dot += x * f64::from(row[d]);
                    }
                }
            } else {
                for (dot, row) in dots.iter_mut().zip(block.chunks(dims)) {
                    for (x, y) in query64.iter().zip(row) {
                        *dot += x * f64::from(*y);
                    }
                }
            }
            let count = block.len() / dims;
            for (offset, dot) in dots.iter().enumerate().take(count) {
                let index = base + offset;
                if self.live[index] {
                    members::count_scored();
                    visit(self.rows[index].entity_id, finish(*dot, self.norms[index]));
                }
            }
        }
        Ok(true)
    }

    /// Offer every live row, in `rowid` order, to each query's top-k. Scores
    /// are exact; rows that provably cannot rank are not scored exactly.
    /// `false` means the copy is unusable and the caller scans `SQLite`.
    fn top_k(&self, queries: &mut [super::pruned::Query<'_>]) -> Result<bool> {
        if !self.usable {
            return Ok(false);
        }
        let dims = self.dims;
        if let Some(first) = self.rows.iter().zip(&self.live).find(|(_, l)| **l)
            && let Some(query) = queries.iter().find(|q| q.values().len() != dims)
        {
            return Err(Error::Store(format!(
                "embedding dimension mismatch: query has {} dims but the stored \
                 vector for entity {} has {} — re-embed after changing the \
                 embedding model/dimension",
                query.values().len(),
                first.0.entity_id,
                dims
            )));
        }
        let mut seq = 0usize;
        for (index, row) in self.data.chunks_exact(dims.max(1)).enumerate() {
            if index.is_multiple_of(2048) {
                crate::time::check_request_deadline()?;
            }
            if !self.live[index] {
                continue;
            }
            let norm = self.norms[index];
            for query in queries.iter_mut() {
                if !query.may_rank(row, norm) {
                    continue;
                }
                let mut dot = 0.0f64;
                for (x, y) in query.values().iter().zip(row) {
                    dot += f64::from(*x) * f64::from(*y);
                }
                let denominator = query.norm() * norm;
                let score = if denominator == 0.0 {
                    0.0
                } else {
                    dot / denominator
                };
                query.top.offer(score, seq, self.rows[index].entity_id);
            }
            seq += 1;
        }
        Ok(true)
    }
}

/// Ends a read transaction this module began; a read has nothing to keep.
struct ReadTransaction<'a>(&'a Connection);

impl Drop for ReadTransaction<'_> {
    fn drop(&mut self) {
        let _ = self.0.execute_batch("ROLLBACK");
    }
}

impl Store {
    /// Older read-only stores without the epoch schema must scan SQLite.
    fn vector_cache_epoch(&self) -> Result<Option<Version>> {
        let installed: bool = self.conn.query_row(
            "SELECT count(*) = 4 FROM sqlite_master WHERE \
             (type = 'table' AND name = 'vector_cache_state') OR \
             (type = 'trigger' AND tbl_name = 'vectors' AND name IN \
              ('vector_cache_insert', 'vector_cache_update', 'vector_cache_delete'))",
            [],
            |r| r.get(0),
        )?;
        if !installed {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT epoch, (SELECT schema_version FROM pragma_schema_version) \
                 FROM vector_cache_state WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    fn vector_cache_slot(&self) -> Option<Slot> {
        let store_id: String = self
            .conn
            .query_row(
                "SELECT store_id FROM store_identity WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .ok()?;
        let key = (self.conn.path().unwrap_or_default().to_owned(), store_id);
        let mut caches = CACHES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(position) = caches.iter().position(|(k, _)| *k == key) {
            let entry = caches.remove(position);
            let slot = Arc::clone(&entry.1);
            caches.push(entry);
            return Some(slot);
        }
        if caches.len() >= MAX_DATABASES {
            caches.remove(0);
        }
        let slot = Slot::default();
        caches.push((key, Arc::clone(&slot)));
        Some(slot)
    }

    fn current_vector_identities(&self) -> Result<Vec<RowIdentity>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid, entity_id, valid_from FROM vectors INDEXED BY idx_vectors_current \
             WHERE valid_to IS NULL",
        )?;
        let mut rows = stmt.query([])?;
        let mut identities = Vec::new();
        while let Some(row) = rows.next()? {
            identities.push(RowIdentity {
                rowid: row.get(0)?,
                entity_id: row.get(1)?,
                since: since_hash(row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?),
            });
        }
        identities.sort_unstable_by_key(|row| row.rowid);
        Ok(identities)
    }

    /// Every current vector's `(entity_id, score)` in `SQL` scan order, from
    /// the shared copy. `None` means the caller scans `SQLite`.
    pub(super) fn cached_current_scores(&self, query: &[f32]) -> Result<Option<Vec<(i64, f64)>>> {
        self.with_current_snapshot(|snapshot| snapshot.score(query))
    }

    /// Each query's top `limit` current vectors from the shared copy, ranked
    /// exactly as the `SQLite` batch scan ranks them: score descending, scan
    /// order breaking ties. The copy is checked against the current rows once
    /// for the whole batch. `None` means the caller scans `SQLite`.
    pub(super) fn cached_current_top_k(
        &self,
        queries: &[&[f32]],
        limit: usize,
    ) -> Result<Option<Vec<RankedScores>>> {
        self.with_current_snapshot(|snapshot| {
            let mut ranked: Vec<_> = queries
                .iter()
                .map(|query| super::pruned::Query::new(query, limit))
                .collect();
            if !snapshot.top_k(&mut ranked)? {
                return Ok(None);
            }
            Ok(Some(
                ranked.into_iter().map(|q| q.top.into_sorted()).collect(),
            ))
        })
    }

    /// Run `use_copy` on the shared copy once it matches the current rows,
    /// refreshing or rebuilding it first when this connection may.
    fn with_current_snapshot<T>(
        &self,
        use_copy: impl FnOnce(&Snapshot) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        if !self.search_config().shared_vector_copy {
            return Ok(None);
        }
        let Some(slot) = self.vector_cache_slot() else {
            return Ok(None);
        };
        let autocommit = self.conn.is_autocommit();
        let transaction = if autocommit {
            self.conn.execute_batch("BEGIN")?;
            Some(ReadTransaction(&self.conn))
        } else {
            None
        };
        let Some(epoch) = self.vector_cache_epoch()? else {
            return Ok(None);
        };
        let current = self.current_vector_identities()?;
        if let Ok(guard) = slot.try_read()
            && let Some(snapshot) = guard.as_ref()
            && snapshot.epoch == epoch
            && snapshot.matches(&current)
        {
            drop(transaction);
            return use_copy(snapshot);
        }
        if !autocommit {
            return Ok(None);
        }
        let Ok(mut guard) = slot.try_write() else {
            return Ok(None);
        };
        let mut snapshot = guard.take().unwrap_or_default();
        if snapshot.epoch != epoch || !snapshot.refresh(&self.conn, &current)? {
            // Release the old copy before reading the new one.
            drop(snapshot);
            snapshot = Snapshot::build(&self.conn, self.compact_vectors_active()?, epoch)?;
        }
        drop(transaction);
        let result = use_copy(&snapshot);
        *guard = Some(snapshot);
        result
    }
}

#[cfg(test)]
#[path = "current_cache_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "current_cache_benchmark.rs"]
mod benchmark;
