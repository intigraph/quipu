//! Page-wise copies for private, single-file in-memory replica snapshots.
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::Path,
};

use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};

use super::{Store, graph_owner::mini_fork::local::read::mounted_file_unchanged};
use crate::{Error, Result};

fn refused() -> Error {
    Error::Store("snapshot requires the original private, standalone file".into())
}

// The caller keeps its validated descriptor open through the copy. Bind
// SQLite's handle to that inode through the path, before and after backup.
fn check(path: &Path, file: &File, writing: bool) -> Result<u64> {
    let held = file.metadata().map_err(|_| refused())?;
    let named = fs::symlink_metadata(path).map_err(|_| refused())?;
    if !path.is_absolute()
        || !named.is_file()
        || named.mode() & 0o077 != 0
        || (named.dev(), named.ino()) != (held.dev(), held.ino())
        || (writing && named.nlink() != 1)
    {
        return Err(refused());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        if !matches!(fs::symlink_metadata(sidecar), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(refused());
        }
    }
    Ok(held.len())
}

fn copy(source: &Connection, dest: &mut Connection) -> Result<()> {
    let backup = Backup::new(source, dest)?;
    loop {
        match backup.step(128)? {
            StepResult::Done => return Ok(()),
            StepResult::More => {}
            _ => return Err(Error::Store("snapshot backup busy or locked".into())),
        }
    }
}

impl Store {
    /// Copy the committed main database into an exclusively created empty file.
    /// The caller owns the private directory, file sync, publication and cleanup.
    /// Keep the file unpublished and the source quiescent until this returns.
    ///
    /// # Errors
    /// Refuses a changed, shared or nonempty destination and propagates copy failures.
    pub fn backup_snapshot_file(&self, path: &Path, file: &File) -> Result<()> {
        if !self.conn.is_autocommit() || check(path, file, true)? != 0 {
            return Err(refused());
        }
        let mut dest = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        if check(path, file, true)? != 0 {
            return Err(refused());
        }
        mounted_file_unchanged(&dest)?;
        // A partial new image is discarded. No recovery sidecar may be
        // required after publishing just the main file.
        dest.execute_batch("PRAGMA journal_mode=MEMORY;")?;
        copy(&self.conn, &mut dest)?;
        mounted_file_unchanged(&dest)?;
        drop(dest);
        if check(path, file, true)? == 0 {
            return Err(refused());
        }
        Ok(())
    }

    /// Copy a cold, private image into a fresh writable in-memory store.
    /// The caller holds the admitted file open and keeps it immutable during the copy.
    ///
    /// # Errors
    /// Refuses incomplete images, changed files, and store initialization errors.
    pub fn open_snapshot_file(path: &Path, file: &File) -> Result<Self> {
        let len = check(path, file, false)?;
        if len == 0 {
            return Err(refused());
        }
        let source = Self::open_cold_read_only(path)?;
        if check(path, file, false)? != len {
            return Err(refused());
        }
        let mut dest = Connection::open_in_memory()?;
        copy(&source.conn, &mut dest)?;
        mounted_file_unchanged(&source.conn)?;
        if check(path, file, false)? != len {
            return Err(refused());
        }
        Self::init(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_file_round_trip_is_detached_and_preserves_rows() {
        let dir = tempfile::tempdir().unwrap();
        let image = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let store = Store::open_in_memory().unwrap();
        store.conn.execute_batch("CREATE TABLE probe(x); INSERT INTO probe VALUES(zeroblob(262144)),(zeroblob(262144)),(zeroblob(262144));").unwrap();
        store
            .backup_snapshot_file(image.path(), image.as_file())
            .unwrap();
        assert!(
            store
                .backup_snapshot_file(image.path(), image.as_file())
                .is_err()
        );
        let resumed = Store::open_snapshot_file(image.path(), image.as_file()).unwrap();
        resumed.conn.execute_batch("DELETE FROM probe").unwrap();
        let again = Store::open_snapshot_file(image.path(), image.as_file()).unwrap();
        let count: i64 = again
            .conn
            .query_row("SELECT count(*) FROM probe", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3);
    }

    #[test]
    fn snapshot_file_refuses_swaps_links_and_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let other = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let store = Store::open_in_memory().unwrap();
        assert!(
            store
                .backup_snapshot_file(other.path(), file.as_file())
                .is_err()
        );
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(file.path(), &link).unwrap();
        assert!(store.backup_snapshot_file(&link, file.as_file()).is_err());
        fs::write(format!("{}-journal", file.path().display()), b"keep").unwrap();
        assert!(
            store
                .backup_snapshot_file(file.path(), file.as_file())
                .is_err()
        );
        assert_eq!(file.as_file().metadata().unwrap().len(), 0);
    }
}
