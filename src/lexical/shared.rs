//! One rank cursor per compatible set of pinned readers.

use crate::{Result, Store};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::Duration,
};

pub(super) struct Winner<T = ()> {
    pub evidence: T,
    pub entity_id: i64,
    // Results from different graphs stay distinct even for one entity IRI.
    pub graph_id: i64,
    pub score: f64,
    // Negative FTS rowids identify canonical documents. Only tie-breaking
    // uses the unsigned fact identity.
    pub rowid: i64,
}

pub(super) type Hits<T = ()> = BTreeMap<i64, Vec<Winner<T>>>;

#[derive(PartialEq)]
pub(super) struct Key {
    pub canonical: bool,
    pub expr: String,
    pub limit: usize,
    pub max: usize,
}

pub(crate) struct Batch {
    observer: Mutex<Connection>,
    version: i64,
    graphs: Vec<i64>,
    completed: Mutex<Option<(Key, Hits)>>,
}

pub(crate) struct Attachment<'a>(&'a Store);

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        self.0.rank_batch.take();
    }
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA main.data_version", [], |r| r.get(0))
}

// A reader without a request budget must never wait on another worker.
fn acquire<T>(lock: &Mutex<T>) -> Result<Option<MutexGuard<'_, T>>> {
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

impl Batch {
    pub(crate) fn start(path: &str, graphs: &[i64]) -> Option<Arc<Self>> {
        if graphs.len() < 2 {
            return None;
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        conn.busy_timeout(Duration::ZERO).ok()?;
        Some(Arc::new(Self {
            version: version(&conn).ok()?,
            observer: Mutex::new(conn),
            graphs: graphs.to_vec(),
            completed: Mutex::new(None),
        }))
    }

    // Compare on ONE autocommit connection before dispatch and after each
    // worker pins its read. An intervening commit disqualifies that worker.
    pub(crate) fn attach<'a>(self: &Arc<Self>, reader: &'a Store) -> Option<Attachment<'a>> {
        if reader.rank_batch.borrow().is_some() || !self.pinned(reader) {
            return None;
        }
        reader.rank_batch.replace(Some(self.clone()));
        Some(Attachment(reader))
    }

    fn pinned(&self, reader: &Store) -> bool {
        let Ok(Some(observer)) = acquire(&self.observer) else {
            return false;
        };
        !reader.conn.is_autocommit()
            && reader.conn.path() == observer.path()
            && version(&observer).ok() == Some(self.version)
    }

    pub(super) fn take(
        &self,
        key: Key,
        graph: i64,
        scan: impl FnOnce(&[i64]) -> Result<Hits>,
    ) -> Result<Option<Vec<Winner>>> {
        if !self.graphs.contains(&graph) {
            return Ok(None);
        }
        let Some(mut slot) = acquire(&self.completed)? else {
            return Ok(None);
        };
        if let Some((previous, hits)) = slot.as_mut() {
            if *previous != key {
                return Ok(None);
            }
            return Ok(hits.remove(&graph));
        }
        let Ok(mut hits) = scan(&self.graphs) else {
            crate::time::check_request_deadline()?;
            return Ok(None);
        };
        let mine = hits.remove(&graph);
        *slot = Some((key, hits));
        Ok(mine)
    }
}

#[cfg(test)]
pub(crate) mod counts {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    static COUNTS: LazyLock<Mutex<HashMap<String, [usize; 2]>>> = LazyLock::new(Default::default);
    pub(crate) fn reset(path: &str) {
        COUNTS.lock().unwrap().insert(path.to_owned(), [0; 2]);
    }
    pub(crate) fn record(path: &str, split: bool) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            count[usize::from(split)] += 1;
        }
    }
    pub(crate) fn finish(path: &str) -> [usize; 2] {
        COUNTS.lock().unwrap().remove(path).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contention_is_bounded_and_scan_errors_allow_independent_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rank.db");
        let path = path.to_str().unwrap();
        let _writer = Connection::open(path).unwrap();
        assert!(Batch::start(path, &[]).is_none());
        let batch = Batch::start(path, &[0, 1]).unwrap();
        let key = || Key {
            canonical: true,
            expr: "needle".into(),
            limit: 1,
            max: 0,
        };
        let held = batch.completed.lock().unwrap();
        assert!(batch.take(key(), 0, |_| unreachable!()).unwrap().is_none());
        {
            let _deadline =
                crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(5)));
            assert!(batch.take(key(), 0, |_| unreachable!()).is_err());
        }
        drop(held);
        assert!(
            batch
                .take(key(), 0, |_| Err(crate::Error::Store("scan failed".into())))
                .unwrap()
                .is_none()
        );
        assert!(
            batch
                .take(key(), 1, |_| Ok(Hits::from([(1, Vec::new())])))
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }
}
