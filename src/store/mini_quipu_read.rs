//! Shared mini identity admission and side-effect-free status opening.
use super::super::has_table;
use super::super::merge::{MergeRefusal, refused};
use super::{MiniForkEntry, MiniQuipu, invalid};
use crate::{Result, Store};
use rusqlite::OptionalExtension;
use std::path::Path;

impl MiniQuipu {
    /// Open an existing mini without migrations, file writes or new sidecars.
    /// Symlinks and nonregular files refuse. Close the local writer first:
    /// an existing WAL refuses rather than ignoring uncheckpointed commits.
    /// Writes through the returned handle fail at SQLite's read-only gate.
    pub fn open_read_only(path: &Path, entry: &MiniForkEntry) -> Result<Self> {
        Ok(Self {
            store: open(path, entry, true)?,
            entry: entry.clone(),
        })
    }
}

pub(crate) fn open(path: &Path, entry: &MiniForkEntry, strict: bool) -> Result<Store> {
    if strict {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|_| invalid("the mini-Quipu file is missing or unreadable"))?;
        if !metadata.file_type().is_file() {
            return Err(invalid(
                "the mini-Quipu path must be a regular file, not a symlink",
            ));
        }
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        if std::fs::symlink_metadata(wal).is_ok() {
            return Err(invalid(
                "the mini-Quipu has a WAL; close its writer and checkpoint before read-only status",
            ));
        }
    }
    let path = path
        .to_str()
        .ok_or_else(|| invalid("the mini-Quipu path is not UTF-8"))?;
    let mini = if strict {
        Store::open_immutable(path)
    } else {
        Store::open_read_only(path)
    }
    .map_err(|_| {
        refused(
            MergeRefusal::ForeignEpoch,
            "the mini-Quipu file cannot be read",
        )
    })?;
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
            return Err(invalid(
                "the mini-Quipu registry entry differs from the materialized entry",
            ));
        }
    }
    Ok(mini)
}
