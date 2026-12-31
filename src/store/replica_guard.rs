//! The write guard of a replica started from a backup ([`crate::follow_start`]).
//!
//! Such a store takes writes from the change feed only. Both parts of the guard
//! follow from the file itself, so they hold in every process and every copy:
//!
//! - **This version.** The marker table makes a writable handle run with
//!   `PRAGMA query_only`, so SQLite refuses every write statement, whichever
//!   code path issues it. The applier lifts that for one frame at a time. So
//!   does the build of the local keyword index, which is derived from the facts.
//! - **Versions that do not know the marker.** Every table has triggers that
//!   call [`GUARD_FUNCTION`], which only this version registers. SQLite cannot
//!   compile a write on such a table without the function, so the statement
//!   fails before it changes anything. An older version stops even earlier: each
//!   writable open runs an insert on `log_epoch`. The same holds for any other
//!   SQLite program.
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use super::Store;
use crate::error::{Error, Result};

/// The function the guard triggers call. An older version reports its name:
/// "no such function: `quipu_replica_from_backup_is_read_only`".
const GUARD_FUNCTION: &str = "quipu_replica_from_backup_is_read_only";

/// Let `conn` compile writes on a guarded store. This admits nothing by itself:
/// a [`Store`] on such a file still runs with `query_only`.
pub(crate) fn register(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        GUARD_FUNCTION,
        0,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_INNOCUOUS,
        |_| Ok(rusqlite::types::Null),
    )
}

/// Put the guard triggers on every table that lacks them. Virtual tables and
/// their shadow tables cannot have triggers; they hold derived rows only.
pub(crate) fn guard_tables(conn: &Connection) -> Result<()> {
    let missing = conn
        .prepare(
            "WITH have(name) AS MATERIALIZED \
                 (SELECT name FROM main.sqlite_master WHERE type = 'trigger') \
             SELECT t.name, o.op FROM pragma_table_list t, \
                 (SELECT 'INSERT' AS op UNION ALL SELECT 'UPDATE' UNION ALL SELECT 'DELETE') o \
             WHERE t.schema = 'main' AND t.type = 'table' AND t.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
               AND 'replica_guard_' || lower(o.op) || '_' || t.name NOT IN (SELECT name FROM have)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    if missing.is_empty() {
        return Ok(());
    }
    let mut ddl = String::from("SAVEPOINT replica_guard;");
    for (table, op) in missing {
        let table = table.replace('"', "\"\"");
        let lower = op.to_ascii_lowercase();
        ddl.push_str(&format!(
            "CREATE TRIGGER main.\"replica_guard_{lower}_{table}\" BEFORE {op} ON \"{table}\" \
             BEGIN SELECT {GUARD_FUNCTION}(); END;"
        ));
    }
    ddl.push_str("RELEASE replica_guard;");
    if let Err(error) = conn.execute_batch(&ddl) {
        super::release::rollback_release(conn, "replica_guard")?;
        return Err(error.into());
    }
    Ok(())
}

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
    /// Close a newly opened writable handle, if this is such a replica. A
    /// table added since the last open gets its guard triggers first.
    pub(super) fn guard_backup_replica(&self) -> Result<()> {
        if started_from_backup(&self.conn)? {
            guard_tables(&self.conn)?;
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
