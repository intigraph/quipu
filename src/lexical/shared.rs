//! One rank cursor per compatible set of pinned readers.
use super::LexicalMatch;
use crate::{Result, Store};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, TryLockError},
    time::Duration,
};

pub(super) type Hits = BTreeMap<i64, Vec<LexicalMatch>>;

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
        if !self.pinned(reader) {
            return None;
        }
        reader.rank_batch.replace(Some(self.clone()));
        Some(Attachment(reader))
    }

    fn pinned(&self, reader: &Store) -> bool {
        let Ok(observer) = self.observer.lock() else {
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
    ) -> Result<Option<Vec<LexicalMatch>>> {
        if !self.graphs.contains(&graph) {
            return Ok(None);
        }
        let mut slot = loop {
            crate::time::check_request_deadline()?;
            match self.completed.try_lock() {
                Ok(lock) => break lock,
                Err(TryLockError::Poisoned(_)) => return Ok(None),
                Err(TryLockError::WouldBlock) => {
                    if crate::time::request_deadline().is_none() {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_micros(250));
                }
            }
        };
        if let Some((previous, hits)) = slot.as_mut() {
            if *previous != key {
                return Ok(None);
            }
            return Ok(hits.remove(&graph));
        }
        let mut hits = match scan(&self.graphs) {
            Ok(hits) => hits,
            Err(_) => {
                crate::time::check_request_deadline()?;
                return Ok(None);
            }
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
