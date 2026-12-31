//! Which source transaction each local transaction of a replica belongs to
//! (`shared-applier-api.md` §6). A replica commits a source transaction as one
//! local transaction per graph, so its own log is numbered locally. A relay
//! serves its children in SOURCE numbering through this map.

use rusqlite::{OptionalExtension, params};

use super::Source;
use crate::error::Result;
use crate::store::Store;

pub(super) const MAP_DDL: &str = "CREATE TABLE IF NOT EXISTS replica_tx_map (\
     local_tx INTEGER PRIMARY KEY, store_id TEXT NOT NULL, log_epoch TEXT NOT NULL, \
     source_tx INTEGER NOT NULL)";

/// Source lineages whose log ended while this replica followed them: the
/// source signed `epoch_end` (or could not frame a transaction). A relay ends
/// its children's sessions on the same lineage, so the end reaches the leaf.
pub(super) const ENDED_DDL: &str = "CREATE TABLE IF NOT EXISTS replica_source_end (\
     store_id TEXT NOT NULL, log_epoch TEXT NOT NULL, reason TEXT NOT NULL, \
     PRIMARY KEY (store_id, log_epoch))";

/// Lineages whose end the source SIGNED: an `epoch_end`, or the opening of a
/// session on a newer epoch of the same store. [`ENDED_DDL`] also holds ends
/// that nobody signed, or that end only this replica. A relay tells a child
/// that arrives later of the end only from here, so it never invents one.
const SIGNED_END_DDL: &str = "CREATE TABLE IF NOT EXISTS replica_signed_end (\
     store_id TEXT NOT NULL, log_epoch TEXT NOT NULL, \
     PRIMARY KEY (store_id, log_epoch))";

/// Record that `source`'s end was signed. The caller has verified the frame
/// with the pinned stream key. Only a store that needs a rebuild gets the table.
pub(super) fn record_signed_end(store: &Store, source: &Source) -> Result<()> {
    store.conn.execute_batch(SIGNED_END_DDL)?;
    store.conn.execute(
        "INSERT OR IGNORE INTO replica_signed_end (store_id, log_epoch) VALUES (?1, ?2)",
        params![source.store_id, source.log_epoch],
    )?;
    Ok(())
}

/// Whether this replica holds a verified, signed end of `source`'s epoch.
pub(crate) fn signed_end(store: &Store, source: &Source) -> Result<bool> {
    let exists: bool = store.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master \
         WHERE type = 'table' AND name = 'replica_signed_end')",
        [],
        |r| r.get(0),
    )?;
    Ok(exists
        && store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM replica_signed_end \
             WHERE store_id = ?1 AND log_epoch = ?2)",
            params![source.store_id, source.log_epoch],
            |r| r.get(0),
        )?)
}

/// Record that `source`'s log ended (the first reason wins).
pub(super) fn record_end(store: &Store, source: &Source, reason: &str) -> Result<()> {
    store.conn.execute(
        "INSERT OR IGNORE INTO replica_source_end (store_id, log_epoch, reason) \
         VALUES (?1, ?2, ?3)",
        params![source.store_id, source.log_epoch, reason],
    )?;
    Ok(())
}

/// Whether this replica can no longer serve `source`: its log ended, or the
/// replica stopped (a persisted stop is never cleared but by a rebuild).
///
/// # Errors
/// [`crate::Error::Sqlite`] if the replica tables cannot be read.
pub fn ended(store: &Store, source: &Source) -> Result<bool> {
    let has = |table: &str| -> Result<bool> {
        Ok(store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?)
    };
    if has("replica_stop")?
        && store
            .conn
            .query_row("SELECT EXISTS (SELECT 1 FROM replica_stop)", [], |r| {
                r.get(0)
            })?
    {
        return Ok(true);
    }
    Ok(has("replica_source_end")?
        && store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM replica_source_end WHERE store_id = ?1 AND log_epoch = ?2)",
            params![source.store_id, source.log_epoch],
            |r| r.get(0),
        )?)
}

/// Record that `local_tx` holds part of `source_tx` (inside the apply savepoint).
pub(super) fn record(store: &Store, source: &Source, local_tx: i64, source_tx: i64) -> Result<()> {
    store.conn.execute(
        "INSERT INTO replica_tx_map (local_tx, store_id, log_epoch, source_tx) \
         VALUES (?1, ?2, ?3, ?4)",
        params![local_tx, source.store_id, source.log_epoch, source_tx],
    )?;
    Ok(())
}

/// The source transaction `local_tx` belongs to, if the applier wrote it.
///
/// # Errors
/// [`crate::Error::Sqlite`] if the map cannot be read.
pub fn source_tx_of(store: &Store, source: &Source, local_tx: i64) -> Result<Option<i64>> {
    if !exists(store)? {
        return Ok(None);
    }
    Ok(store
        .conn
        .query_row(
            "SELECT source_tx FROM replica_tx_map \
             WHERE local_tx = ?1 AND store_id = ?2 AND log_epoch = ?3",
            params![local_tx, source.store_id, source.log_epoch],
            |r| r.get(0),
        )
        .optional()?)
}

/// The last local transaction holding source transactions at or below
/// `source_tx`: a relay's local cursor for a child at that source cursor.
/// `None` when nothing that old is mapped (the child is behind the relay's
/// own bootstrap).
///
/// # Errors
/// [`crate::Error::Sqlite`] if the map cannot be read.
pub fn local_cursor(store: &Store, source: &Source, source_tx: i64) -> Result<Option<i64>> {
    if !exists(store)? {
        return Ok(None);
    }
    let floor: Option<i64> = store.conn.query_row(
        "SELECT MIN(source_tx) FROM replica_tx_map WHERE store_id = ?1 AND log_epoch = ?2",
        params![source.store_id, source.log_epoch],
        |r| r.get(0),
    )?;
    if floor.is_none_or(|f| source_tx < f) {
        return Ok(None);
    }
    Ok(store.conn.query_row(
        "SELECT MAX(local_tx) FROM replica_tx_map \
         WHERE store_id = ?1 AND log_epoch = ?2 AND source_tx <= ?3",
        params![source.store_id, source.log_epoch, source_tx],
        |r| r.get(0),
    )?)
}

fn exists(store: &Store) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'replica_tx_map')",
        [],
        |r| r.get(0),
    )?)
}

/// Where a replica stands, read without writing: the source it follows, the
/// last applied source transaction and the verified coverage. `None` when the
/// store is not (yet) a replica.
///
/// # Errors
/// [`crate::Error::Sqlite`] if the replica tables cannot be read.
pub fn position(store: &Store) -> Result<Option<(Source, i64, Option<i64>)>> {
    let has = |table: &str| -> Result<bool> {
        Ok(store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?)
    };
    if !has("replica_progress")? {
        return Ok(None);
    }
    let Some((source, source_tx)) = store
        .conn
        .query_row(
            "SELECT store_id, log_epoch, source_tx FROM replica_progress WHERE id = 1",
            [],
            |r| {
                Ok((
                    Source {
                        store_id: r.get(0)?,
                        log_epoch: r.get(1)?,
                    },
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let coverage = if has("replica_coverage")? {
        store
            .conn
            .query_row(
                "SELECT watermark FROM replica_coverage \
                 WHERE id = 1 AND store_id = ?1 AND log_epoch = ?2",
                params![source.store_id, source.log_epoch],
                |r| r.get(0),
            )
            .optional()?
    } else {
        None
    };
    Ok(Some((source, source_tx, coverage)))
}

pub(crate) fn coverage_time(store: &Store, watermark: i64, relay: bool) -> Result<Option<String>> {
    let sql = if relay {
        "SELECT timestamp FROM replica_coverage_time WHERE watermark = ?1"
    } else {
        "SELECT timestamp FROM transactions WHERE id = ?1"
    };
    Ok(store
        .conn
        .query_row(sql, [watermark], |row| row.get(0))
        .optional()?)
}
