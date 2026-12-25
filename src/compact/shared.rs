//! One memo of a database's prefix bindings, shared by all its connections.
//!
//! Replaying the shape history parses every version ever loaded, which takes
//! seconds on a long history. A memo per connection repeated that for every
//! pooled reader, and a reader that only ever rendered inside a read snapshot
//! repeated it for every query, because the memo was stored in autocommit
//! only. Here the connections of one database share the memo and take turns
//! filling it, so a history is parsed once per process.
//!
//! **What may be published.** Any connection without a pending write sees
//! committed rows only, inside a read snapshot as well as outside one. A
//! connection with a pending write reads the memo and never adds to it.
//!
//! **What an entry means.** A history is identified by its row count and
//! highest rowid. An entry is exact for its own history however many rows were
//! added while it was computed: a later snapshot extends it, and an earlier
//! one looks for its own.
//!
//! **Why an identity never repeats.** Snapshots that no memo knows of may
//! still read an old history, in this process or another, so what is safe
//! follows from the file alone. Every write that adds or changes a row's text
//! gives the table a highest rowid it never had:
//!
//! - A loaded version goes above every row present, including one it replaces
//!   at the same instant ([`next_rowid`]).
//! - A follower's install that continues the held table appends to it. Any
//!   other install starts at a random rowid ([`unrepeated_rowid`]).
//! - Row replication gives a new or changed version, and after a removal the
//!   newest remaining one, the next rowid.
//! - Only a follower can empty the table, and the empty history has no
//!   bindings to confuse. The next version written there starts at a random
//!   rowid too.
use std::cell::OnceCell;
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::{Mutex, MutexGuard};
use rusqlite::{MAIN_DB, TransactionState};

use super::PrefixMap;
use crate::error::Result;
use crate::store::Store;

/// Histories kept at once: the current one, and those that snapshots opened
/// just before a shape load still read.
const KEPT: usize = 4;
/// How often a connection waiting for its turn looks for a cancelled request.
const TURN_CHECK: Duration = Duration::from_millis(50);

#[cfg(test)]
thread_local! {
    /// Runs once, after the next row this thread replays.
    pub(super) static AFTER_ROW: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A shape history's identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct History {
    count: i64,
    max_rowid: i64,
}

impl History {
    fn read(store: &Store) -> Result<Self> {
        Ok(store.conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM shapes",
            [],
            |row| {
                Ok(Self {
                    count: row.get(0)?,
                    max_rowid: row.get(1)?,
                })
            },
        )?)
    }
}

/// The bindings established by one history.
#[derive(Clone, Debug, Default)]
pub(super) struct Entry {
    at: History,
    pub(super) prefixes: PrefixMap,
}

impl Entry {
    /// Replay every row after this entry's, in load order. On an error the
    /// entry holds the rows before the one that failed, which is itself exact.
    pub(super) fn extend(&mut self, store: &Store) -> Result<()> {
        let mut statement = store
            .conn
            .prepare("SELECT turtle, rowid FROM shapes WHERE rowid > ?1 ORDER BY rowid")?;
        let mut rows = statement.query([self.at.max_rowid])?;
        while let Some(row) = rows.next()? {
            #[cfg(test)]
            super::REPLAYED_ROWS.with(|n| n.set(n.get() + 1));
            self.prefixes.establish(&row.get::<_, String>(0)?)?;
            self.at = History {
                count: self.at.count + 1,
                max_rowid: row.get(1)?,
            };
            #[cfg(test)]
            if let Some(hook) = AFTER_ROW.with(|slot| slot.borrow_mut().take()) {
                hook();
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Memo {
    /// Oldest publication first.
    entries: Mutex<Vec<Entry>>,
    /// Held by the connection that is replaying. Taken BEFORE `entries`,
    /// never while holding it.
    turn: Mutex<()>,
}

impl Memo {
    fn find(&self, at: History) -> Option<PrefixMap> {
        let entries = self.entries.lock();
        let entry = entries.iter().find(|entry| entry.at == at)?;
        Some(entry.prefixes.clone())
    }

    fn publish(&self, entry: Entry) {
        let mut entries = self.entries.lock();
        if entries.iter().all(|held| held.at != entry.at) {
            if entries.len() == KEPT {
                entries.remove(0);
            }
            entries.push(entry);
        }
    }

    /// The longest entry that this connection's history continues, proven by
    /// counting the rows it covers. An empty entry when there is none.
    fn base(&self, store: &Store, at: History) -> Result<Entry> {
        let mut held = self.entries.lock().clone();
        held.sort_by_key(|entry| std::cmp::Reverse(entry.at.max_rowid));
        for entry in held {
            if entry.at.max_rowid >= at.max_rowid || entry.at.count >= at.count {
                continue;
            }
            let covered: i64 = store.conn.query_row(
                "SELECT COUNT(*) FROM shapes WHERE rowid <= ?1",
                [entry.at.max_rowid],
                |row| row.get(0),
            )?;
            if covered == entry.at.count {
                return Ok(entry);
            }
        }
        Ok(Entry::default())
    }

    /// Wait for the connection that is replaying, if any. The wait ends early
    /// only as the request itself does: cancelled, or out of its budget.
    fn turn(&self) -> Result<MutexGuard<'_, ()>> {
        loop {
            if let Some(turn) = self.turn.try_lock_for(TURN_CHECK) {
                return Ok(turn);
            }
            crate::sparql::cancellation::check()?;
            crate::time::check_request_deadline()?;
        }
    }

    /// Compute this snapshot's bindings and publish them. The caller holds the
    /// turn and a read snapshot without a pending write.
    fn fill(&self, store: &Store) -> Result<PrefixMap> {
        let at = History::read(store)?;
        if let Some(prefixes) = self.find(at) {
            return Ok(prefixes);
        }
        let mut entry = self.base(store, at)?;
        let replayed = entry.extend(store);
        // Published on an error too: an interrupted replay is continued by the
        // next connection rather than repeated.
        self.publish(entry.clone());
        replayed.map(|()| entry.prefixes)
    }
}

/// A connection's hold on its database's memo, taken on first use.
#[derive(Debug, Default)]
pub(crate) struct Handle(OnceCell<Arc<Memo>>);

impl Handle {
    fn memo(&self, store: &Store) -> &Memo {
        self.0.get_or_init(|| join(store))
    }
}

/// The rowid for a shape version about to be written: one that no version,
/// present or gone, has had. Read it before removing a version.
pub(crate) fn next_rowid(store: &Store) -> Result<i64> {
    let highest: Option<i64> =
        store
            .conn
            .query_row("SELECT MAX(rowid) FROM shapes", [], |row| row.get(0))?;
    if let Some(highest) = highest {
        return Ok(highest + 1);
    }
    // An applier creates this table before it applies anything, and only an
    // applier can have emptied the history.
    let follower: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema \
         WHERE type = 'table' AND name = 'replica_progress')",
        [],
        |row| row.get(0),
    )?;
    if follower { unrepeated_rowid() } else { Ok(1) }
}

/// A random first rowid for a table that does not continue the one before it:
/// 61 random bits, above any table numbered from 1, with room to append.
pub(crate) fn unrepeated_rowid() -> Result<i64> {
    use ring::rand::{SecureRandom as _, SystemRandom};
    let mut bytes = [0_u8; 8];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| crate::Error::Store("cannot generate a shape rowid".into()))?;
    Ok((i64::from_le_bytes(bytes) & ((1 << 62) - 1)) | (1 << 32))
}

/// See [`PrefixMap::from_store`].
pub(super) fn bindings(store: &Store) -> Result<PrefixMap> {
    let at = History::read(store)?;
    let memo = store.prefix_memo.memo(store);
    if let Some(prefixes) = memo.find(at) {
        return Ok(prefixes);
    }
    if store.conn.transaction_state(Some(MAIN_DB))? == TransactionState::Write {
        // Rows a rollback could discard: private to this call. A writer never
        // waits for a reader's replay here.
        let mut entry = memo.base(store, at)?;
        entry.extend(store)?;
        return Ok(entry.prefixes);
    }
    let _turn = memo.turn()?;
    // One snapshot for the identity and the rows it names.
    let snapshot = store
        .conn
        .is_autocommit()
        .then(|| store.conn.unchecked_transaction())
        .transpose()?;
    let prefixes = memo.fill(store)?;
    if let Some(snapshot) = snapshot {
        snapshot.commit()?;
    }
    Ok(prefixes)
}

impl Store {
    /// Keep this database's shared prefix bindings for as long as this store
    /// is open, so that what another connection computes outlives it.
    pub fn hold_prefix_bindings(&self) {
        self.prefix_memo.memo(self);
    }
}

/// The open file and the store in it. A database replaced at the same path is
/// another file, and a new store in the same file has another id.
#[derive(Debug, PartialEq, Eq)]
struct Database {
    store_id: String,
    file: FileId,
}

#[cfg(unix)]
type FileId = (u64, u64);
/// An open database file cannot be replaced here, so its path identifies it.
#[cfg(not(unix))]
type FileId = std::path::PathBuf;

#[cfg(unix)]
fn file_id(path: &str) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt as _;
    let file = std::fs::metadata(path).ok()?;
    Some((file.dev(), file.ino()))
}

#[cfg(not(unix))]
fn file_id(path: &str) -> Option<FileId> {
    std::fs::canonicalize(path).ok()
}

impl Database {
    /// `None` for an in-memory database or a file without a store identity:
    /// those keep a memo of their own.
    fn of(store: &Store) -> Option<Self> {
        let path = store.conn.path().filter(|path| !path.is_empty())?;
        let file = file_id(path)?;
        let store_id = store.store_id().ok()?;
        Some(Self { store_id, file })
    }
}

/// Memos in use. A memo is dropped with the last connection that holds it.
static MEMOS: Mutex<Vec<(Database, Weak<Memo>)>> = Mutex::new(Vec::new());

fn join(store: &Store) -> Arc<Memo> {
    let Some(database) = Database::of(store) else {
        return Arc::default();
    };
    let mut memos = MEMOS.lock();
    memos.retain(|(_, memo)| memo.strong_count() > 0);
    let held = memos.iter().find(|(key, _)| *key == database);
    if let Some(memo) = held.and_then(|(_, memo)| memo.upgrade()) {
        return memo;
    }
    let memo = Arc::default();
    memos.push((database, Arc::downgrade(&memo)));
    memo
}
