//! Prune watermarks for the ROOT event log.
//!
//! A filtered read (`types=entity.lapsed`) legitimately skips offsets, so a
//! reader cannot tell from the offsets it receives whether a gap was an
//! unrelated event or one it needed that retention deleted. These watermarks
//! record what was deleted, so the server can tell it instead.
//!
//! - `event_prune_floor(type, through_offset)` holds, per event type, the
//!   highest offset ever deleted from `events`. An `AFTER DELETE` trigger
//!   maintains it, so it commits atomically with the delete that moved it and
//!   holds for any binary or tool that deletes ROOT rows, not only
//!   [`Store::prune_events_batch`].
//! - `event_history_floor.unknown_through` covers deletions made before the
//!   trigger existed. It is seeded once, on the first writable open with this
//!   code. When the retained log is exactly offsets `1..=high` (nothing was
//!   ever deleted) it is 0. Otherwise it is `high`, the highest offset ever
//!   assigned: what was deleted before then is unknown, so every cursor below
//!   it is treated as having lost history, whatever its filter.
//!
//! A read after `since` filtered to types `T` has lost history exactly when
//! `since < pruned_through`, where `pruned_through` is the larger of
//! `unknown_through` and the watermark of every type in `T` (every type when
//! unfiltered). If `since >= pruned_through`, no deleted row of a matching
//! type lies after `since`, so every gap is a filter skip. If it is below a
//! type watermark, the row at that watermark is a deleted, matching event.
//! The `group` filter is not tracked, so a pruned event of a matching type in
//! another group also reports loss: a false alarm, never a silent loss.

use rusqlite::{Connection, OptionalExtension as _, params};

use crate::{Result, Store};

impl Store {
    /// Create the ROOT prune watermarks and their trigger, and seed
    /// `unknown_through` once. Idempotent; the seed is keyed on its own row,
    /// so an open interrupted between creating the tables and seeding seeds
    /// on the next open.
    pub(super) fn migrate_event_prune_floor(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS event_prune_floor (
                 type           TEXT    PRIMARY KEY,
                 through_offset INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS event_history_floor (
                 id              INTEGER PRIMARY KEY CHECK (id = 1),
                 unknown_through INTEGER NOT NULL
             );
             CREATE TRIGGER IF NOT EXISTS events_prune_floor AFTER DELETE ON events
             BEGIN
                 INSERT INTO event_prune_floor (type, through_offset)
                 VALUES (old.type, old.\"offset\")
                 ON CONFLICT(type) DO UPDATE SET
                     through_offset = MAX(through_offset, excluded.through_offset);
             END;",
        )?;
        let seeded = conn
            .prepare("SELECT 1 FROM event_history_floor WHERE id = 1")?
            .exists([])?;
        if !seeded {
            let unknown = unknown_history_through(conn)?;
            conn.execute(
                "INSERT INTO event_history_floor (id, unknown_through) VALUES (1, ?1)",
                params![unknown],
            )?;
        }
        Ok(())
    }

    /// The highest ROOT offset at or below which an event matching `types`
    /// (any type when `None` or empty) may have been deleted; 0 when none
    /// was. A read with `since` below it has lost history.
    ///
    /// Read it AFTER the page it qualifies: a prune committing in between can
    /// then only raise it (a false alarm), never hide a deletion.
    ///
    /// A read-only handle on a store no writer has migrated has no
    /// watermarks, so it falls back to the seed rule: nothing lost only when
    /// the log is provably complete.
    ///
    /// # Errors
    /// [`crate::Error::Sqlite`] if the read fails.
    pub fn root_events_pruned_through(&self, types: Option<&[String]>) -> Result<i64> {
        let migrated = self
            .conn
            .prepare(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' \
                 AND name = 'event_history_floor'",
            )?
            .exists([])?;
        if !migrated {
            return unknown_history_through(&self.conn);
        }
        let unknown: i64 = self
            .conn
            .query_row(
                "SELECT unknown_through FROM event_history_floor WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .map_or_else(|| unknown_history_through(&self.conn), Ok)?;
        let typed: i64 = match types.filter(|t| !t.is_empty()) {
            None => self.conn.query_row(
                "SELECT COALESCE(MAX(through_offset), 0) FROM event_prune_floor",
                [],
                |r| r.get(0),
            )?,
            Some(types) => {
                let mut stmt = self
                    .conn
                    .prepare("SELECT through_offset FROM event_prune_floor WHERE type = ?1")?;
                let mut max = 0;
                for t in types {
                    if let Some(v) = stmt.query_row(params![t], |r| r.get(0)).optional()? {
                        max = i64::max(max, v);
                    }
                }
                max
            }
        };
        Ok(unknown.max(typed))
    }
}

/// 0 when the ROOT log provably lost nothing (it holds exactly the offsets
/// `1..=high`, `high` being the highest offset ever assigned), else `high`.
fn unknown_history_through(conn: &Connection) -> Result<i64> {
    let (count, max): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(\"offset\"), 0) FROM events",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let seq: i64 = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'events'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let high = max.max(seq);
    Ok(if count == high { 0 } else { high })
}

#[cfg(test)]
#[path = "events_history_tests.rs"]
mod tests;
