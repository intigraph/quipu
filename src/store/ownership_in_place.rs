//! Offline recovery of a bare, enforced snapshot. The database commit is
//! the only activation point. Never rotate a working placement here.
use super::super::{Binding, Store, failure, host, sidecar, transfer};
use crate::Result;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    fs::{self, File},
    io::Write,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

/// `SQLite` transaction locks miss idle connections, including inspection-only
/// handles. Probe for open descriptors before opening our own connection, and
/// retain the server-compatible flock until after `SQLite` closes.
fn offline(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .open(path)
        .map_err(failure)?;
    let meta = file.metadata().map_err(failure)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(failure("expected a regular snapshot with no hard links"));
    }
    file.try_lock().map_err(failure)?;
    for mode in [libc::F_WRLCK, libc::F_UNLCK] {
        // SAFETY: the descriptor is live and F_SETLEASE takes an integer.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLEASE, mode) };
        if rc == -1 {
            return Err(failure(format!(
                "snapshot is open or exclusive access cannot be established: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
    Ok(file)
}

impl Store {
    /// Bind a bare enforced snapshot in place for independent disaster recovery.
    /// Run in a dedicated process with a trusted, offline directory. Stop all
    /// other writers of this lineage first. No other placement is retired.
    pub fn restore_independent_in_place(source: &str) -> Result<String> {
        recover(Path::new(source), |_| {})
    }
}

fn recover(source: &Path, boundary: impl Fn(bool)) -> Result<String> {
    let path = source.canonicalize().map_err(failure)?;
    let guard = offline(&path)?;
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(std::time::Duration::ZERO)?;
    let lease = crate::store::writer_lease::Lease::claim(&conn)?
        .ok_or_else(|| failure("missing disk writer lease"))?;
    lease.claim_exclusive()?;
    conn.execute_batch("PRAGMA locking_mode=EXCLUSIVE; PRAGMA synchronous=FULL;")?;
    let store = Store::with_connection(conn);
    let tx = rusqlite::Transaction::new_unchecked(&store.conn, TransactionBehavior::Exclusive)?;
    crate::store::ownership_startup::require_unenrolled(&tx)?;
    transfer::require_live(&path)?;
    if !super::marked_on(&tx)? {
        return Err(failure("in-place recovery requires an enforced snapshot"));
    }
    super::admit(&tx, true)?;
    let destination = sidecar(&path);
    if destination.try_exists().map_err(failure)? {
        return Err(failure("ownership record exists; expected a bare snapshot"));
    }
    let valid: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name IN ('facts','attestation_bindings'))
         AND EXISTS(SELECT 1 FROM ownership_enforcement WHERE id=1 AND length(adopted_epoch)>0)
         AND (SELECT count(*) FROM store_identity)=1 AND (SELECT count(*) FROM log_epoch)=1
         AND EXISTS(SELECT 1 FROM store_identity WHERE id=1 AND length(store_id)>0)
         AND EXISTS(SELECT 1 FROM log_epoch WHERE id=1 AND length(epoch)>0)",
        [], |r| r.get(0))?;
    if !valid {
        return Err(failure("incomplete snapshot"));
    }

    let epoch = store.mint_log_epoch("independent in-place recovery")?;
    if tx.execute(
        "UPDATE ownership_enforcement SET adopted_epoch=?1 WHERE id=1 AND phase='ready'",
        [&epoch],
    )? != 1
    {
        return Err(failure("missing ready marker"));
    }
    let parent = path.parent().ok_or_else(|| failure("missing parent"))?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(failure)?;
    let binding = Binding {
        version: 1,
        host: host()?,
        path: path.clone(),
        store_id: store.store_id()?,
        adopted_epoch: epoch.clone(),
    };
    staged
        .write_all(&serde_json::to_vec_pretty(&binding).map_err(failure)?)
        .map_err(failure)?;
    staged.as_file().sync_all().map_err(failure)?;
    let current = fs::metadata(&path).map_err(failure)?;
    let original = guard.metadata().map_err(failure)?;
    if !Store::main_file_unchanged(&tx)
        || current.ino() != original.ino()
        || current.dev() != original.dev()
        || current.nlink() != 1
    {
        return Err(failure("snapshot path changed"));
    }
    // A crash before COMMIT leaves a record for an epoch that the database
    // never adopted. Ordinary opens therefore still refuse writes.
    staged.persist_noclobber(destination).map_err(failure)?;
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(failure)?;
    store.require_ownership()?;
    boundary(false);
    tx.commit()?;
    boundary(true);
    Ok(epoch)
}

#[cfg(test)]
#[path = "ownership_in_place_tests.rs"]
mod tests;
