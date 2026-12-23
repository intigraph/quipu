//! Local, one-shot relocation of an unenrolled native placement.
//! The `SQLite` writer lock orders the barrier against every physical commit.
//! A create-only tombstone outside `SQLite` also survives restoring old DB bytes.
//! No file, nonce or receipt supplied by a caller can authorize activation.
use super::{Store, failure, sidecar};
use crate::error::Result;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

fn tombstone(path: &Path) -> PathBuf {
    sidecar(path).with_extension("retired")
}

fn absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failure(e)),
        Ok(_) => Err(failure(format!(
            "placement already reserved: {}",
            path.display()
        ))),
    }
}

pub(super) fn require_live(path: &Path) -> Result<()> {
    absent(&tombstone(path))
}

fn sync_parent(path: &Path) -> Result<()> {
    File::open(path.parent().ok_or_else(|| failure("missing parent"))?)
        .and_then(|dir| dir.sync_all())
        .map_err(failure)
}

fn writer(path: &Path) -> Result<Store> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(std::time::Duration::ZERO)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    Ok(Store::with_connection(conn))
}

impl Store {
    /// Irreversibly retire a verified, unenrolled local placement and move
    /// its sealed state to a new path on this host. Requires trusted native
    /// directories. Never accepts an existing copy or a remote certificate.
    ///
    /// An error may leave zero writers. Preserve both files and all sidecars
    /// for reconciliation. Do not retry by removing a retirement record.
    pub fn transfer_local(
        source: &str,
        destination: &str,
        expected_store_id: &str,
        expected_epoch: &str,
    ) -> Result<String> {
        relocate(
            source,
            destination,
            expected_store_id,
            expected_epoch,
            || {},
        )
    }
}

pub(in crate::store) fn relocate(
    source: &str,
    destination: &str,
    expected_store_id: &str,
    expected_epoch: &str,
    after_install: impl FnOnce(),
) -> Result<String> {
    let path = Path::new(source).canonicalize().map_err(failure)?;
    let target = std::path::absolute(destination).map_err(failure)?;
    let parent = target
        .parent()
        .ok_or_else(|| failure("missing parent"))?
        .canonicalize()
        .map_err(failure)?;
    let target = parent.join(
        target
            .file_name()
            .ok_or_else(|| failure("missing filename"))?,
    );
    absent(&target)?;
    absent(&sidecar(&target))?;
    require_live(&target)?;
    let snapshot = tempfile::NamedTempFile::new_in(&parent).map_err(failure)?;
    let name = snapshot
        .path()
        .to_str()
        .ok_or_else(|| failure("invalid snapshot path"))?;
    let origin = writer(&path)?;
    if fs::metadata(&path).map_err(failure)?.nlink() != 1 {
        return Err(failure("source has multiple links"));
    }
    let _lease = super::super::writer_lease::Lease::claim(&origin.conn)?;
    let tx = rusqlite::Transaction::new_unchecked(&origin.conn, TransactionBehavior::Immediate)?;
    super::super::ownership_startup::require_unenrolled(&tx)?;
    origin.require_ownership()?;
    if origin.store_id()? != expected_store_id || origin.log_epoch()? != expected_epoch {
        return Err(failure("stale transfer predecessor"));
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='replica_progress')",
        [],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(failure("replicas cannot transfer ownership"));
    }
    let seal = super::super::open::new_urn_uuid("local retirement")?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "version": 1, "source": path, "destination": target,
        "store_id": expected_store_id, "epoch": expected_epoch, "seal": seal,
    }))
    .map_err(failure)?;
    // From create_new onward even a torn record denies admission. Hold
    // the write lock through file and directory sync and the DB barrier.
    let journal = tombstone(&path);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .read(true)
        .mode(0o600)
        .open(&journal)
        .map_err(failure)?;
    super::super::ownership_latch::regular(&file)?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(failure)?;
    sync_parent(&journal)?;
    if tx.execute(
        "UPDATE ownership_enforcement SET phase='pending', adopted_epoch=?1
             WHERE id=1 AND phase='ready'",
        [&seal],
    )? != 1
    {
        return Err(failure("source barrier failed"));
    }
    tx.commit()?;

    // Only a fresh snapshot of the fenced source can reach this path.
    // The pending marker also keeps an interrupted destination closed.
    origin.conn.execute("VACUUM INTO ?1", [name])?;
    snapshot.as_file().sync_all().map_err(failure)?;
    let installed = snapshot.persist_noclobber(&target).map_err(failure)?;
    sync_parent(&target)?;
    after_install();
    let successor = writer(&target)?;
    let _destination_lease = super::super::writer_lease::Lease::claim(&successor.conn)?;
    let tx = rusqlite::Transaction::new_unchecked(&successor.conn, TransactionBehavior::Immediate)?;
    super::super::ownership_startup::require_unenrolled(&tx)?;
    require_live(&target)?;
    let record = file.metadata().map_err(failure)?;
    let observed = fs::symlink_metadata(&journal).map_err(failure)?;
    let mut stored = Vec::new();
    file.rewind().map_err(failure)?;
    file.take(bytes.len() as u64 + 1)
        .read_to_end(&mut stored)
        .map_err(failure)?;
    let pinned = installed.metadata().map_err(failure)?;
    let current = fs::symlink_metadata(&target).map_err(failure)?;
    if (pinned.dev(), pinned.ino()) != (current.dev(), current.ino())
        || (record.dev(), record.ino()) != (observed.dev(), observed.ino())
        || stored != bytes
        || successor.store_id()? != expected_store_id
        || successor.log_epoch()? != expected_epoch
    {
        return Err(failure("transfer evidence changed"));
    }
    let epoch = successor.mint_log_epoch("local ownership transfer")?;
    if tx.execute(
        "UPDATE ownership_enforcement SET phase='ready', adopted_epoch=?1
             WHERE id=1 AND phase='pending' AND adopted_epoch=?2",
        [&epoch, &seal],
    )? != 1
    {
        return Err(failure("destination lacks the sealed cut"));
    }
    successor.bind_creation()?;
    successor.require_ownership()?;
    tx.commit()?;
    Ok(epoch)
}
