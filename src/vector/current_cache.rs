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
//! on deletion of a current row, byte/key updates and inserts at or below the
//! persistent high water mark, detecting reuse even when all three identity
//! fields are equal. Deleting a closed row changes no copy and no epoch.
//!
//! **Consistency.** The copy changes only inside a read transaction with no
//! pending write: one this module opens, or a caller's read snapshot such as
//! the one each `/search` shard holds. It never holds uncommitted rows. A
//! connection with a pending write may use the copy when it matches exactly,
//! and otherwise scans `SQLite`.
//!
//! **Memory.** A search that finds the copy busy waits up to [`COPY_WAIT`]
//! for it rather than scanning `SQLite`, and scoring holds the lock shared.
//! Every commit makes the next reader refresh the copy under the exclusive
//! lock, and a fallback scan reads every vector blob through that reader's
//! page cache. Concurrent readers falling back after each write filled every
//! pooled connection's cache with vector pages at once: on a lab copy with an
//! 8-reader pool and a 12 GiB budget, one 32-write batch under search load
//! added 2 GB of anonymous memory, and 136 MB with small caches.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use parking_lot::{RwLock, RwLockWriteGuard};
use rusqlite::{Connection, OptionalExtension, params};

use super::squared_norm;
use crate::time::check_request_deadline;
use crate::{Result, Store};

/// Databases with a copy at once. A server opens one; parallel tests open many.
const MAX_DATABASES: usize = if cfg!(test) { 256 } else { 4 };
/// Rows scored together. Each row keeps its own sequential f64 sum, so the
/// interleaving changes no result; it only hides the add latency.
const BLOCK: usize = 8;
/// The longest a search waits for another connection's refresh or build of
/// the copy before scanning `SQLite` itself. A refresh after a write takes
/// milliseconds; only a full build can outlast this.
const COPY_WAIT: Duration = Duration::from_secs(2);
/// The same limit while a server's startup load runs. That load has no request
/// deadline to discard it, so what is left of it is shorter than a scan of the
/// same rows, and a scan beside it would slow both.
const LOAD_WAIT: Duration = Duration::from_secs(30);

type Key = (String, String);
type Slot = Arc<SharedCopy>;

/// One database's copy, and whether a startup load is building it.
#[derive(Default)]
struct SharedCopy {
    copy: RwLock<Option<Snapshot>>,
    loading: AtomicBool,
}

impl std::ops::Deref for SharedCopy {
    type Target = RwLock<Option<Snapshot>>;

    fn deref(&self) -> &Self::Target {
        &self.copy
    }
}

/// Marks a startup load for as long as it runs, however it ends.
struct Loading(Slot);

impl Loading {
    fn start(slot: Slot) -> Self {
        slot.loading.store(true, Ordering::Release);
        Self(slot)
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        self.0.loading.store(false, Ordering::Release);
    }
}

/// Mutation epoch and schema cookie, both read from the search's SQL snapshot.
type Version = (i64, i64);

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
            if snapshot.rows.len().is_multiple_of(256) {
                check_request_deadline()?;
            }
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
            check_request_deadline()?;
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
            if identities.len().is_multiple_of(1024) {
                check_request_deadline()?;
            }
            identities.push(RowIdentity {
                rowid: row.get(0)?,
                entity_id: row.get(1)?,
                since: since_hash(row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?),
            });
        }
        check_request_deadline()?;
        identities.sort_unstable_by_key(|row| row.rowid);
        Ok(identities)
    }

    /// Every current vector's `(entity_id, score)` in `SQL` scan order, from
    /// the shared copy. `None` means the caller scans `SQLite`.
    pub(super) fn cached_current_scores(&self, query: &[f32]) -> Result<Option<Vec<(i64, f64)>>> {
        self.with_current_copy(|snapshot| snapshot.score(query, None))
    }

    /// [`Self::cached_current_scores`] without the rows below `min_score`.
    pub(super) fn cached_scores_at_least(
        &self,
        query: &[f32],
        min_score: f64,
    ) -> Result<Option<Vec<(i64, f64)>>> {
        self.with_current_copy(|snapshot| snapshot.score(query, Some(min_score)))
    }

    /// Bring the shared copy up to date without scoring anything. Returns its
    /// live row count, or `None` when searches must scan `SQLite` instead.
    /// Searches arriving meanwhile wait for it, up to [`LOAD_WAIT`].
    pub(super) fn load_current_copy(&self) -> Result<Option<usize>> {
        let _loading = self.vector_cache_slot().map(Loading::start);
        self.with_current_copy(|copy| Ok(copy.usable.then(|| copy.rows.len() - copy.dead)))
    }

    /// Any one current embedding, or `None` for a store without vectors.
    pub(super) fn any_current_embedding(&self) -> Result<Option<Vec<f32>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT embedding FROM vectors INDEXED BY idx_vectors_current \
                 WHERE valid_to IS NULL LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(blob.map(|blob| super::bytes_to_f32_slice(&blob)))
    }

    /// Run `read` against the shared copy once it matches the current rows.
    /// `None` means the copy is unavailable and the caller scans `SQLite`.
    fn with_current_copy<T>(
        &self,
        read: impl FnOnce(&Snapshot) -> Result<Option<T>>,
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
        let fresh = |copy: &Option<Snapshot>| {
            copy.as_ref()
                .is_some_and(|s| s.epoch == epoch && s.matches(&current))
        };
        // Both acquisitions share one wait cap. Only a live request can
        // fall back to a full SQL scan when that cap is reached.
        let cap = if slot.loading.load(Ordering::Acquire) {
            LOAD_WAIT
        } else {
            COPY_WAIT
        };
        let wait = crate::time::request_deadline().map_or(cap, |d| d.remaining_duration().min(cap));
        let until = Instant::now() + wait;
        let guard = slot.try_read_until(until);
        check_request_deadline()?;
        let Some(guard) = guard else {
            return Ok(None);
        };
        if fresh(&guard) {
            drop(transaction);
            return guard.as_ref().map_or(Ok(None), read);
        }
        drop(guard);
        // A read-only snapshot holds committed rows only, so it may build the
        // copy. `/search` runs every shard inside one; refusing it there left
        // the copy cold and every request scanning `SQLite`. A pending write
        // still scans.
        if !autocommit
            && !matches!(
                self.conn.transaction_state(Some(rusqlite::MAIN_DB)),
                Ok(rusqlite::TransactionState::None | rusqlite::TransactionState::Read)
            )
        {
            return Ok(None);
        }
        let guard = slot.try_write_until(until);
        check_request_deadline()?;
        let Some(mut guard) = guard else {
            return Ok(None);
        };
        // Another connection may have brought it to this snapshot meanwhile.
        if !fresh(&guard) {
            check_request_deadline()?;
            let mut snapshot = guard.take().unwrap_or_default();
            if snapshot.epoch != epoch || !snapshot.refresh(&self.conn, &current)? {
                // Release the old copy before reading the new one.
                drop(snapshot);
                snapshot = Snapshot::build(&self.conn, self.compact_vectors_active()?, epoch)?;
            }
            *guard = Some(snapshot);
        }
        drop(transaction);
        // Score shared, so readers of the same snapshot do not wait or scan.
        let guard = RwLockWriteGuard::downgrade(guard);
        guard.as_ref().map_or(Ok(None), read)
    }
}

#[path = "current_cache_batch.rs"]
mod batch;

#[path = "current_cache_score.rs"]
mod score;
#[cfg(test)]
pub(super) use score::SCORE_THREADS;

#[cfg(test)]
#[path = "current_cache_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "current_cache_benchmark.rs"]
mod benchmark;

#[cfg(test)]
#[path = "scan_phase_benchmark_tests.rs"]
mod phase_benchmark;

#[cfg(test)]
#[path = "cold_start_benchmark_tests.rs"]
mod cold_start;

#[cfg(test)]
#[path = "scan_split_benchmark_tests.rs"]
mod scan_split;
