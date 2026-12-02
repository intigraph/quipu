//! Shared mini identity admission and side-effect-free status opening.
use super::super::has_table;
use super::super::merge::{MergeRefusal, refused};
use super::{MiniForkEntry, MiniQuipu, classified, invalid};
use crate::{Result, Store};
use rusqlite::OptionalExtension;
use std::path::Path;

impl Store {
    /// Open one cold existing file without migrations, symlink following or
    /// new SQLite sidecars. Refuses a WAL; the owner must keep the source cold
    /// for this reader's lifetime. This grants no ownership capability.
    pub fn open_cold_read_only(path: &Path) -> Result<Self> {
        open_strict(path, || {})
    }
}

impl MiniQuipu {
    /// Open an existing mini without migrations, file writes or new sidecars.
    /// Symlinks and nonregular files refuse. Close the local writer first:
    /// an existing WAL refuses rather than ignoring uncheckpointed commits.
    /// Writes through the returned handle fail at SQLite's read-only gate.
    pub fn open_read_only(path: &Path, entry: &MiniForkEntry) -> Result<Self> {
        Ok(Self {
            store: open(path, entry, true)?,
            entry: entry.clone(),
            identity_source: super::IdentitySource::Home,
        })
    }
}

pub(crate) fn open(path: &Path, entry: &MiniForkEntry, strict: bool) -> Result<Store> {
    let mini = if strict {
        open_strict(path, || {})
    } else {
        let path = path
            .to_str()
            .ok_or_else(|| invalid("the mini-Quipu path is not UTF-8"))?;
        Store::open_read_only(path).map_err(|_| {
            refused(
                MergeRefusal::ForeignEpoch,
                "the mini-Quipu file cannot be read",
            )
        })
    }?;
    if strict {
        mini.conn
            .prepare("SELECT e, a, v, g, tx, valid_from, valid_to, retracted_tx FROM facts LIMIT 0")
            .map_err(|_| {
                invalid(
                    "unsupported mini-Quipu schema; migrate with a writer before read-only status",
                )
            })?;
    }
    let minted: Option<String> = if has_table(&mini, "mini_quipu_identity")? {
        mini.conn
            .query_row(
                "SELECT store_id FROM mini_quipu_identity WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?
    } else {
        None
    };
    let own = mini.store_id()?;
    if minted.as_deref() != Some(own.as_str())
        || own != entry.store_id
        || mini.log_epoch()? != entry.log_epoch
    {
        return Err(refused(
            MergeRefusal::ForeignEpoch,
            "the file is not the mini-Quipu identity and epoch the registry records",
        ));
    }
    if strict {
        let json: String = mini.conn.query_row(
            "SELECT entry FROM mini_quipu_identity WHERE id = 1",
            [],
            |r| r.get(0),
        )?;
        let mut recorded: MiniForkEntry = serde_json::from_str(&json)
            .map_err(|_| invalid("unsupported mini-Quipu registry entry schema"))?;
        recorded.merged_head = entry.merged_head;
        recorded.last_merge = entry.last_merge.clone();
        if &recorded != entry {
            return Err(classified(
                crate::mini_quipu_refusal::Refusal::WrongOwner,
                "the mini-Quipu registry entry differs from the materialized entry",
            ));
        }
    }
    Ok(mini)
}

fn admit_path(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| invalid("the mini-Quipu file is missing or unreadable"))?;
    if !metadata.file_type().is_file() {
        return Err(invalid(
            "the mini-Quipu path must be a regular file, not a symlink",
        ));
    }
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    match std::fs::symlink_metadata(wal) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(invalid(
            "the mini-Quipu has a WAL or unreadable WAL path; close its writer and checkpoint before read-only status",
        )),
    }
}

/// The hook makes replacement at the former check/open gap deterministic in tests.
/// Never use `open_immutable` here: its WAL fallback can create sidecars.
pub(crate) fn open_strict(path: &Path, after_admission: impl FnOnce()) -> Result<Store> {
    use rusqlite::{Connection, OpenFlags};
    admit_path(path)?;
    after_admission();
    let path_str = path
        .to_str()
        .ok_or_else(|| invalid("the mini-Quipu path is not UTF-8"))?;
    let escaped = path_str
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let conn = Connection::open_with_flags(
        format!("file:{escaped}?immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    // Recheck WAL admission, then bind it to the descriptor SQLite actually opened.
    admit_path(path)?;
    mounted_file_unchanged(&conn)?;
    conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA query_only=ON;")?;
    Ok(Store::with_connection(conn))
}

#[allow(unsafe_code)]
pub(super) fn mounted_file_unchanged(conn: &rusqlite::Connection) -> Result<()> {
    let mut moved: std::os::raw::c_int = -1;
    // SAFETY: the live connection is exclusively borrowed here; SQLite writes
    // one c_int to the initialized stack slot. Unsupported VFSes fail closed.
    let rc = unsafe {
        rusqlite::ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            rusqlite::ffi::SQLITE_FCNTL_HAS_MOVED,
            (&raw mut moved).cast(),
        )
    };
    if rc != rusqlite::ffi::SQLITE_OK || moved != 0 {
        return Err(invalid(
            "the opened mini-Quipu file moved or cannot be verified",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_descriptor_check_detects_replacement() {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let path = dir.path().join("mini.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA user_version = 1").unwrap();
        drop(conn);
        let store = open_strict(&path, || {}).unwrap();
        mounted_file_unchanged(&store.conn).unwrap();
        std::fs::rename(&path, dir.path().join("original.db")).unwrap();
        let replacement = rusqlite::Connection::open(&path).unwrap();
        replacement
            .execute_batch("PRAGMA user_version = 2")
            .unwrap();
        assert!(mounted_file_unchanged(&store.conn).is_err());
    }
}
