//! Proof that several readers of one request see the same committed state.

use crate::{Result, Store};
use rusqlite::{Connection, OpenFlags};
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::Duration,
};

/// One autocommit connection that noted the store's version before the
/// request's readers pinned their snapshots.
pub(crate) struct SnapshotPin {
    observer: Mutex<Connection>,
    version: i64,
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA main.data_version", [], |r| r.get(0))
}

/// Take `lock` within the request budget. A caller without a budget must never
/// wait on another worker, so it gets `None` when the lock is busy.
pub(crate) fn acquire<T>(lock: &Mutex<T>) -> Result<Option<MutexGuard<'_, T>>> {
    loop {
        crate::time::check_request_deadline()?;
        match lock.try_lock() {
            Ok(lock) => return Ok(Some(lock)),
            Err(TryLockError::Poisoned(_)) => return Ok(None),
            Err(TryLockError::WouldBlock) => {
                if crate::time::request_deadline().is_none() {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_micros(250));
            }
        }
    }
}

impl SnapshotPin {
    pub(crate) fn start(path: &str) -> Option<Arc<Self>> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        conn.busy_timeout(Duration::ZERO).ok()?;
        Some(Arc::new(Self {
            version: version(&conn).ok()?,
            observer: Mutex::new(conn),
        }))
    }

    /// Whether `reader` holds the snapshot this pin saw. The version is
    /// compared on ONE autocommit connection before dispatch and after the
    /// reader pinned its read, so an intervening commit disqualifies it.
    pub(crate) fn holds(&self, reader: &Store) -> bool {
        let Ok(Some(observer)) = acquire(&self.observer) else {
            return false;
        };
        !reader.conn.is_autocommit()
            && reader.conn.path() == observer.path()
            && version(&observer).ok() == Some(self.version)
    }
}
