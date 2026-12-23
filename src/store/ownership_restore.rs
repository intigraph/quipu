//! Restore a snapshot into a new, locally owned placement.
//!
//! A restore keeps the source `store_id` and never retires the source, so it
//! cannot grant exclusivity. A snapshot of an enforced store therefore needs
//! an explicit independent-recovery choice. That choice lifts only this
//! refusal: enrolled, retired and incomplete sources refuse either way.
use super::{Store, failure, marked_on};
use crate::error::Result;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::path::Path;

/// Refuse a marked database unless its adoption is complete and the operator
/// chose independent recovery. An unmarked legacy database passes.
fn admit(conn: &Connection, independent: bool) -> Result<()> {
    if !marked_on(conn)? {
        return Ok(());
    }
    let (rows, ready): (i64, i64) = conn.query_row(
        "SELECT count(*), coalesce(sum(version=1 AND phase='ready'),0) FROM ownership_enforcement",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if (rows, ready) != (1, 1) {
        return Err(failure(
            "incomplete, retired or malformed source ownership; refusing restore",
        ));
    }
    if !independent {
        return Err(failure(
            "refusing to restore a snapshot of an enforced store: its original owner, or a \
             successor, may still write under the same store_id, and this restore would not \
             stop it. For deliberate disaster recovery, confirm that writer is stopped and use \
             --independent-recovery (library: Store::restore_independent)",
        ));
    }
    Ok(())
}

fn restore(source: &str, destination: &str, independent: bool) -> Result<String> {
    let conn = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    super::super::ownership_startup::require_unenrolled(&conn)?;
    // An interrupted transfer can leave a retired path whose database still
    // says ready; its record beside the file is authoritative.
    #[cfg(unix)]
    super::transfer::require_live(&Path::new(source).canonicalize().map_err(failure)?)?;
    admit(&conn, independent)?;
    let reserved = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(Path::new(destination))
        .map_err(failure)?;
    drop(reserved);
    conn.execute("VACUUM INTO ?1", [destination])?;
    // The source may have been adopted since the check above. The copy is the
    // state actually being restored, so judge it again before binding it.
    admit(
        &Connection::open_with_flags(destination, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        independent,
    )?;
    Store::bind_snapshot(destination)
}

impl Store {
    /// Restore a consistent `SQLite` snapshot to a new destination, then adopt it.
    /// Existing destinations are refused; the source is never modified.
    ///
    /// Refuses a snapshot of an enforced store before creating anything. Use
    /// [`Store::restore_independent`] for deliberate disaster recovery.
    pub fn restore(source: &str, destination: &str) -> Result<String> {
        restore(source, destination, false)
    }

    /// Restore a snapshot of an enforced store as an independent recovery.
    ///
    /// The result keeps the source `store_id` with a fresh epoch and is NOT
    /// exclusive: this neither stops nor retires any other writer of that
    /// lineage. Enrolled, retired and incomplete sources still refuse.
    pub fn restore_independent(source: &str, destination: &str) -> Result<String> {
        restore(source, destination, true)
    }
}

#[cfg(all(test, unix))]
#[path = "ownership_restore_tests.rs"]
mod tests;
