//! Restore a snapshot into a new, locally owned placement.
//!
//! A restore keeps the source `store_id` and never retires the source, so it
//! cannot grant exclusivity. A snapshot of an enforced store therefore needs
//! an explicit independent-recovery choice. That choice lifts only this
//! refusal: enrolled, retired and incomplete sources refuse either way.
#[cfg(not(target_arch = "wasm32"))]
use super::marked_on;
use super::{Store, failure};
use crate::error::Result;
#[cfg(not(target_arch = "wasm32"))]
use rusqlite::{Connection, OpenFlags};
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

/// Refuse a marked database unless its adoption is complete and the operator
/// chose independent recovery. An unmarked legacy database passes.
#[cfg(not(target_arch = "wasm32"))]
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

/// Every refusal happens before the destination name exists: the copy is made
/// and judged in a staging directory, then published without replacing
/// anything. Cleanup only ever removes that staging directory. It is owner-only
/// on Unix; elsewhere it has the platform's default access for the parent.
#[cfg(not(target_arch = "wasm32"))]
fn restore(
    source: &str,
    destination: &str,
    independent: bool,
    after_check: impl FnOnce(),
    before_publish: impl FnOnce(),
) -> Result<String> {
    let conn = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    #[cfg(unix)]
    let origin = Path::new(source).canonicalize().map_err(failure)?;
    let check = |conn: &Connection| -> Result<()> {
        super::super::ownership_startup::require_unenrolled(conn)?;
        // An interrupted transfer can leave a retired path whose database
        // still says ready; its record beside the file is authoritative.
        #[cfg(unix)]
        super::transfer::require_live(&origin)?;
        admit(conn, independent)
    };
    check(&conn)?;
    let target = std::path::absolute(destination).map_err(failure)?;
    // Early answer only, to avoid a wasted copy. Publishing decides.
    if fs::symlink_metadata(&target).is_ok() {
        return Err(failure("restore destination already exists"));
    }
    let parent = target.parent().ok_or_else(|| failure("missing parent"))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".quipu-restore-");
    // Private from creation, whatever the umask: the copy holds the whole
    // store, and a killed process can leave it behind in a shared parent.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let staging = builder.tempdir_in(parent).map_err(failure)?;
    let staged = staging.path().join("copy.db");
    after_check();
    conn.execute(
        "VACUUM INTO ?1",
        [staged.to_str().ok_or_else(|| failure("invalid path"))?],
    )?;
    // The source may have been adopted, enrolled or retired since the first
    // check. The copy is the state being restored, so judge it as well.
    check(&Connection::open_with_flags(
        &staged,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)?;
    before_publish();
    tempfile::TempPath::try_from_path(staged)
        .map_err(failure)?
        .persist_noclobber(&target)
        .map_err(failure)?;
    Store::bind_snapshot(destination)
}

/// Staging needs a native filesystem, so a wasm build refuses every restore.
#[cfg(target_arch = "wasm32")]
fn restore(
    _source: &str,
    _destination: &str,
    _independent: bool,
    _after_check: impl FnOnce(),
    _before_publish: impl FnOnce(),
) -> Result<String> {
    Err(failure(
        "restore is unavailable in wasm32: it requires a native filesystem",
    ))
}

impl Store {
    /// Restore a consistent `SQLite` snapshot to a new destination, then adopt it.
    /// Existing destinations are refused; the source is never modified.
    ///
    /// Refuses a snapshot of an enforced store and leaves no output. Use
    /// [`Store::restore_independent`] for deliberate disaster recovery.
    pub fn restore(source: &str, destination: &str) -> Result<String> {
        restore(source, destination, false, || {}, || {})
    }

    /// Restore a snapshot of an enforced store as an independent recovery.
    ///
    /// The result keeps the source `store_id` with a fresh epoch and is NOT
    /// exclusive: this neither stops nor retires any other writer of that
    /// lineage. Enrolled, retired and incomplete sources still refuse.
    pub fn restore_independent(source: &str, destination: &str) -> Result<String> {
        restore(source, destination, true, || {}, || {})
    }
}

#[cfg(all(test, unix))]
#[path = "ownership_restore_tests.rs"]
mod tests;

#[cfg(target_os = "linux")]
#[path = "ownership_in_place.rs"]
mod in_place;
