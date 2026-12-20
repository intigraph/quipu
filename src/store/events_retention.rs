//! Event-log retention (quipu-9z9, aegis-jio5.5).
//!
//! Deletes events whose `ts` is older than a cutoff AND that every registered
//! consumer has already committed past. With rows in `consumers`, only ROOT
//! offsets at or below `MIN(committed_offset)` are eligible, so an event a
//! consumer has not consumed is kept however old it is, a committed cursor
//! never points at a hole, and a lagging consumer's backlog stays on disk.
//! Named-graph events wait only on that graph's consumers. With NO registered
//! consumers there is no cursor to honour and age alone decides.
//!
//! A consumer is registered only by committing a cursor (`POST
//! /events/commit`, `/events/graph/commit`). A reader that only pulls
//! `/events?since=` or streams SSE is not protected. It can still detect what it lost: every
//! ROOT delete moves a watermark (see `events_history`).
//!
//! `ts` is compared as an instant through `julianday`, because the log holds
//! `Z`, numeric-offset and other forms: a text comparison against a `Z`
//! cutoff deletes offset-form rows that are still inside the window. A `ts`
//! that `julianday` cannot parse (for example `reactive`) is kept rather
//! than guessed at.
//!
//! Offsets are `AUTOINCREMENT`, so pruning never causes offset reuse. What
//! retention gives up is genesis replay: a consumer registering after a
//! prune replays from the oldest retained event.
//!
//! Each log carries an expression index on that same instant, so a batch
//! walks only the rows older than the cutoff. Without it, the last batch of
//! every pass (the one that finds fewer than `limit` rows) scanned the whole
//! retained log under the writer lock. The index maps SQLite clock keywords to NULL:
//! SQLite refuses `julianday('now')` inside an index, which would refuse the
//! insert, and `now` was never older than a cutoff, so it stays kept.

use rusqlite::{Connection, params};

use crate::{Result, Store};

/// SQLite date parsing stops at NUL. Inspect up to one character more
/// than the longest clock keyword so the guard matches that behavior.
/// The instant of `ts` exactly as the retention indexes store it. The prune
/// predicates must spell this same expression for SQLite to use the index.
const INSTANT: &str = "julianday(CASE WHEN lower(substr(ts, 1, 10)) IN ('now','subsec','subsecond') THEN NULL ELSE ts END)";

/// `events` index name, exposed to tests that check the plan.
pub(crate) const EVENTS_INSTANT_INDEX: &str = "idx_events_instant";
/// `graph_events` index name, exposed to tests that check the plan.
pub(crate) const GRAPH_EVENTS_INSTANT_INDEX: &str = "idx_graph_events_instant";

/// Additive migration: the retention instant indexes. No rows change;
/// rollback is `DROP INDEX` of both, after which the prune is correct again
/// but rescans the log on its last batch.
pub(super) fn migrate_event_instant_index(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS main.{EVENTS_INSTANT_INDEX} ON events({INSTANT});\
         CREATE INDEX IF NOT EXISTS main.{GRAPH_EVENTS_INSTANT_INDEX} ON graph_events({INSTANT});"
    ))?;
    Ok(())
}

/// The ROOT prune statement. Walks the instant index oldest first and stops
/// at `limit`, so its cost follows the rows deleted, not the log size.
pub(crate) fn root_prune_sql() -> String {
    format!(
        "DELETE FROM events WHERE \"offset\" IN (\
             SELECT \"offset\" FROM events \
             WHERE {INSTANT} < julianday(?1) AND \"offset\" <= ?2 \
             ORDER BY {INSTANT}, \"offset\" LIMIT ?3)"
    )
}

/// The named-graph prune statement; same walk as [`root_prune_sql`].
pub(crate) fn graph_prune_sql() -> String {
    format!(
        "DELETE FROM graph_events WHERE \"offset\" IN (\
             SELECT \"offset\" FROM graph_events \
             WHERE {INSTANT} < julianday(?1) \
               AND \"offset\" <= COALESCE((SELECT MIN(c.committed_offset) \
                   FROM graph_consumers c WHERE c.graph = graph_events.graph), ?2) \
             ORDER BY {INSTANT}, \"offset\" LIMIT ?3)"
    )
}

impl Store {
    /// Delete up to `limit` eligible events (ROOT first, then named graphs)
    /// older than `older_than` (an ISO-8601 instant) and return how many
    /// were deleted. The oldest instants go first (ties by offset), so
    /// repeated calls drain a backlog oldest first; a call returning less than
    /// `limit` found nothing more to delete. Each call is one bounded statement per table, so a
    /// caller can release the store lock between calls.
    ///
    /// # Errors
    /// [`crate::Error::Sqlite`] if a read or delete fails.
    pub fn prune_events_batch(&self, older_than: &str, limit: usize) -> Result<usize> {
        if limit == 0 {
            return Ok(0);
        }
        let cap = i64::try_from(limit).unwrap_or(i64::MAX);
        let safe: i64 = self.conn.query_row(
            "SELECT COALESCE(MIN(committed_offset), ?1) FROM consumers",
            params![i64::MAX],
            |r| r.get(0),
        )?;
        let root = self
            .conn
            .prepare_cached(&root_prune_sql())?
            .execute(params![older_than, safe, cap])?;
        let left = cap - i64::try_from(root).unwrap_or(cap);
        if left <= 0 || !self.has_graph_events()? {
            return Ok(root);
        }
        let graph = self
            .conn
            .prepare_cached(&graph_prune_sql())?
            .execute(params![older_than, i64::MAX, left])?;
        Ok(root + graph)
    }

    /// `ts` of the lowest-offset ROOT event still retained, or `None` for an
    /// empty log. Counts over the log (for example `quipu events refusals`)
    /// cover only events from here on once retention has pruned.
    ///
    /// # Errors
    /// [`crate::Error::Sqlite`] if the read fails.
    pub fn oldest_retained_event_ts(&self) -> Result<Option<String>> {
        use rusqlite::OptionalExtension as _;
        Ok(self
            .conn
            .query_row(
                "SELECT ts FROM events ORDER BY \"offset\" LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Prune every eligible event older than `older_than`, in batches, and
    /// return how many were deleted. For callers that hold the store for the
    /// whole prune (tests, the CLI); the server uses
    /// [`Self::prune_events_batch`] so it can release the lock between
    /// batches.
    ///
    /// # Errors
    /// [`crate::Error::Sqlite`] if a read or delete fails.
    pub fn prune_events(&self, older_than: &str) -> Result<u64> {
        const BATCH: usize = 10_000;
        let mut total = 0u64;
        loop {
            let n = self.prune_events_batch(older_than, BATCH)?;
            total += n as u64;
            if n < BATCH {
                return Ok(total);
            }
        }
    }
}

#[cfg(test)]
#[path = "events_retention_tests.rs"]
mod tests;
