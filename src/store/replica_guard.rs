//! The write guard of a replica started from a backup ([`crate::follow_start`]).
//!
//! Such a store takes writes from the change feed only. The marker table is in
//! the file, so the rule holds in every process and in every copy. A writable
//! handle on it runs with `PRAGMA query_only`, so SQLite itself refuses every
//! write statement, whichever code path issues it. The applier lifts that for
//! one frame at a time. So does the build of the local keyword index, which is
//! derived from the facts.
use rusqlite::Connection;

use super::Store;
use crate::error::{Error, Result};

/// Refuse when `conn` is on a replica started from a backup.
pub(crate) fn refuse(conn: &Connection) -> Result<()> {
    if started_from_backup(conn)? {
        return Err(Error::PolicyDenied(
            "read-only replica: this store was started from a backup and only \
             `quipu follow` writes to it; send writes to the primary"
                .into(),
        ));
    }
    Ok(())
}

fn started_from_backup(conn: &Connection) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master \
             WHERE type='table' AND name='replica_backup_start')",
        )?
        .query_row([], |r| r.get(0))?)
}

impl Store {
    /// Close a newly opened writable handle, if this is such a replica.
    pub(super) fn guard_backup_replica(&self) -> Result<()> {
        if started_from_backup(&self.conn)? {
            self.conn.execute_batch("PRAGMA query_only=ON")?;
        }
        Ok(())
    }

    /// The named refusal for writers that ask first.
    pub(super) fn refuse_backup_replica_write(&self) -> Result<()> {
        if self.replica_apply.get() {
            return Ok(());
        }
        refuse(&self.conn)
    }

    /// Admit or end replica maintenance on this handle; returns the previous
    /// state, to be restored. On any other store it changes nothing.
    pub(crate) fn admit_replica_apply(&self, admitted: bool) -> Result<bool> {
        let before = self.replica_apply.get();
        if before != admitted && started_from_backup(&self.conn)? {
            self.conn.execute_batch(if admitted {
                "PRAGMA query_only=OFF"
            } else {
                "PRAGMA query_only=ON"
            })?;
        }
        self.replica_apply.set(admitted);
        Ok(before)
    }

    /// Run `work` as replica maintenance.
    pub(crate) fn as_replica_apply<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let before = self.admit_replica_apply(true)?;
        let result = work();
        self.admit_replica_apply(before)?;
        result
    }
}
