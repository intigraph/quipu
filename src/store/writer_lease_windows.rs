//! Windows writable stores hold exclusive, nonblocking native admission.
//! The sibling keeps the lifetime lock separate from SQLite's own byte locks.
//! Unix keeps its existing shared admission and graph-owner upgrade semantics.

use crate::{Error, Result};
use rusqlite::Connection;
use std::{fs::File, path::Path, sync::Arc};

pub(super) struct Lease {
    _file: File,
}

impl Lease {
    pub(super) fn claim(conn: &Connection) -> Result<Option<Arc<Self>>> {
        let Some(path) = conn.path().filter(|p| !p.is_empty()) else {
            return Ok(None);
        };
        let sibling = super::ownership_latch::sibling(Path::new(path), ".writer-lease")?;
        let denied = |error| Error::PolicyDenied(format!("native writer lease: {error}"));
        let file = super::ownership_latch::no_follow(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false),
        )
        .open(sibling)
        .map_err(denied)?;
        super::ownership_latch::regular(&file)?;
        // std uses LockFileEx on Windows. Closing the retained file releases
        // the lock, including when the holding process exits unexpectedly.
        file.try_lock().map_err(|error| {
            Error::PolicyDenied(format!("native writer lease: another writable Store is active or admission unavailable: {error}"))
        })?;
        Ok(Some(Arc::new(Self { _file: file })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_writer_is_refused_until_the_last_lease_reference_drops() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("store.db");
        let first = Connection::open(&path).unwrap();
        let second = Connection::open(&path).unwrap();
        let held = Lease::claim(&first).unwrap().unwrap();
        let retained = Arc::clone(&held);
        drop(held);
        let error = Lease::claim(&second)
            .err()
            .expect("competing writer refused");
        assert!(error.to_string().contains("native writer lease"), "{error}");
        drop(retained);
        assert!(Lease::claim(&second).unwrap().is_some());
    }

    #[test]
    fn in_memory_stores_need_no_file_lease() {
        assert!(
            Lease::claim(&Connection::open_in_memory().unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn writable_store_holds_admission_while_read_only_pool_remains_available() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("store.db");
        let path = path.to_str().unwrap();
        let held = crate::store::Store::open(path).unwrap();
        let reader = crate::store::Store::open_read_only(path).unwrap();
        let error = crate::store::Store::open(path)
            .err()
            .expect("second Store refused");
        assert!(error.to_string().contains("native writer lease"), "{error}");
        drop(held);
        drop(crate::store::Store::open(path).unwrap());
        drop(reader);
    }
}
