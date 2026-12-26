//! Proof that several readers of one request see the same committed state.

use crate::{Result, Store};
use rusqlite::{Connection, OpenFlags};
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::Duration,
};

/// One autocommit connection that reads the store's version before and after a
/// reader of the request pins its snapshot.
pub(crate) struct SnapshotPin {
    observer: Mutex<Connection>,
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
        // A version that cannot be read could never prove a shared state.
        version(&conn).ok()?;
        Some(Arc::new(Self {
            observer: Mutex::new(conn),
        }))
    }

    /// The store's version now, or `None` if it cannot be read in time.
    pub(crate) fn current(&self) -> Option<i64> {
        version(&*acquire(&self.observer).ok()??).ok()
    }

    /// Whether `reader` holds the state at `before`, a version that this pin
    /// returned before `reader` opened its snapshot. The version is compared on
    /// ONE autocommit connection before dispatch and after the reader pinned
    /// its read, so an intervening commit disqualifies it.
    pub(crate) fn holds_version(&self, reader: &Store, before: i64) -> bool {
        let Ok(Some(observer)) = acquire(&self.observer) else {
            return false;
        };
        !reader.conn.is_autocommit()
            && reader.conn.path() == observer.path()
            && version(&observer).ok() == Some(before)
    }
}

/// Work that readers of one committed state share, kept for the newest state.
///
/// A reader opens its snapshot when its turn comes, so a commit during the
/// request splits the readers into groups. Each group shares its own `T`: a
/// commit then costs one more computation, not one for every later reader.
/// Readers of an older state keep what they already hold.
pub(crate) struct PerState<T> {
    pin: Arc<SnapshotPin>,
    start: Option<i64>,
    newest: Mutex<Option<(i64, Arc<T>)>>,
}

impl<T> PerState<T> {
    pub(crate) fn new(pin: Arc<SnapshotPin>) -> Self {
        Self {
            start: pin.current(),
            pin,
            newest: Mutex::new(None),
        }
    }

    /// The store's version now. Read it before a reader opens its snapshot.
    #[cfg(test)]
    pub(crate) fn version(&self) -> Option<i64> {
        self.pin.current()
    }

    /// What the readers of the state at `version` share, or `None` unless
    /// `reader` is proven to hold that state.
    pub(crate) fn get(
        &self,
        reader: &Store,
        version: i64,
        make: impl FnOnce() -> T,
    ) -> Option<Arc<T>> {
        if self.start != Some(version) || !self.pin.holds_version(reader, version) {
            return None;
        }
        let mut newest = acquire(&self.newest).ok()??;
        match newest.as_ref() {
            Some((state, shared)) if *state == version => Some(Arc::clone(shared)),
            _ => {
                let shared = Arc::new(make());
                *newest = Some((version, Arc::clone(&shared)));
                Some(shared)
            }
        }
    }
}
