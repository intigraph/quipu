//! Cold retirement admission. The configured directory's owner is trusted;
//! other users cannot replace its entries during this handle's lifetime.
use super::{MiniForkEntry, MiniQuipu, file, read};
use crate::{Result, Store, mini_quipu_refusal::Refusal};
use rusqlite::{Connection, OpenFlags};
use std::{fs::Metadata, os::unix::fs::MetadataExt, path::Path};

fn denied() -> crate::Error {
    Refusal::ConfinedPath.error("cold mini writable admission refused before writes")
}

fn metadata(path: &Path) -> Result<Metadata> {
    let m = std::fs::symlink_metadata(path).map_err(|_| denied())?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(denied());
    }
    Ok(m)
}

fn same(path: &Path, expected: &Metadata) -> Result<()> {
    let m = metadata(path)?;
    if m.dev() != expected.dev() || m.ino() != expected.ino() {
        return Err(denied());
    }
    Ok(())
}

fn sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sibling = path.as_os_str().to_owned();
        sibling.push(suffix);
        match std::fs::symlink_metadata(sibling) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(denied()),
        }
    }
    // Materialization created this lease. Do not create one on a refusal.
    let mut lease = path.as_os_str().to_owned();
    lease.push(".writer-lease");
    metadata(Path::new(&lease))?;
    Ok(())
}

pub(crate) fn open(path: &Path, entry: &MiniForkEntry) -> Result<MiniQuipu> {
    open_after_admission(path, entry, || {})
}

fn open_after_admission(
    path: &Path,
    entry: &MiniForkEntry,
    after_admission: impl FnOnce(),
) -> Result<MiniQuipu> {
    let store = open_store(
        path,
        |path| MiniQuipu::open_read_only(path, entry).map(|mini| mini.store),
        after_admission,
    )?;
    Ok(MiniQuipu {
        store,
        entry: entry.clone(),
        identity_source: super::IdentitySource::Home,
    })
}

pub(super) fn open_store(
    path: &Path,
    inspect: impl FnOnce(&Path) -> Result<Store>,
    after_admission: impl FnOnce(),
) -> Result<Store> {
    let root = path.parent().ok_or_else(denied)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(denied)?;
    file::private_confined(root, name)?;
    let root_before = std::fs::symlink_metadata(root).map_err(|_| denied())?;
    // private_confined excludes all group/world access. Check the owner too.
    #[allow(unsafe_code)]
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if root_before.uid() != uid {
        return Err(denied());
    }
    let expected = metadata(path)?;
    sidecars(path)?;
    // Validate schema, full registry descriptor and identity without recovery,
    // migrations or sidecars. Keep that inode pinned through writable open.
    let inspected = inspect(path)?;
    same(path, &expected)?;
    after_admission();
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| denied())?;
    // No SQL has run on the writable connection. SQLite open alone neither
    // initializes a database nor recovers a journal. Bind the descriptor before
    // allowing any SQL that could recover or create WAL sidecars.
    same(path, &expected)?;
    let root_after = std::fs::symlink_metadata(root).map_err(|_| denied())?;
    if root_before.dev() != root_after.dev() || root_before.ino() != root_after.ino() {
        return Err(denied());
    }
    sidecars(path)?;
    read::mounted_file_unchanged(&conn)?;
    read::mounted_file_unchanged(&inspected.conn)?;
    // From the first writable SQL onward an I/O failure may leave sidecars.
    // Preserve UNKNOWN rather than claiming a zero-write refusal.
    let admit = || -> Result<Store> {
        let mut store = Store::with_connection(conn);
        store.writer_lease = crate::store::writer_lease::Lease::claim(&store.conn)?;
        store.conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        Ok(store)
    };
    let store = admit().map_err(|_| {
        Refusal::CleanupUnknown.error("cold mini writable admission outcome unknown")
    })?;
    // Closing a descriptor would release SQLite POSIX locks, so close the
    // immutable inspection handle before retirement acquires a transaction.
    drop(inspected);
    Ok(store)
}

#[cfg(test)]
#[path = "mini_quipu_writable_tests.rs"]
mod tests;
