//! Separate private, bounded receipt ledger. No producer enrollment or worker.
//!
//! Only process-minted captures can supply native reports. Missing captures are
//! ambiguous: retained receipts do not certify route/generation membership.
//! The cursor is an accounted-for scan position, never a complete denominator.
use super::{Capture, Completion};
use crate::{Error, Result, Store};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

mod classification;
pub use classification::Witness;
mod source;
#[cfg(test)]
mod tests;

const MAX_ROWS: usize = 64;
const MAX_SINK_BYTES: i64 = 64 * 1024 * 1024;
const MAX_ROW_BYTES: usize = 4096;

fn refuse(reason: &str) -> Error {
    Error::CannotVerify(format!("shadow durable ledger: {reason}"))
}

/// Expected private fixture scope, not authenticated operator enrollment.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// Native store identity.
    pub store_id: String,
    /// Exact native log epoch.
    pub log_epoch: String,
    /// Explicit process-capture generation.
    pub generation: u64,
    /// Exact source revision, retained as private evidence, never a label.
    pub source_revision: String,
}

/// Immutable lexicographic receipt source position; not a transaction count.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// Positive data transaction; zero is the initial sentinel only.
    pub tx: i64,
    /// Native receipt nonce, never guessed from tx.
    pub nonce: String,
}

/// Value-free durable totals. Attempts and enrolled coverage remain incomplete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Unique verified positive-data receipt identities accounted for.
    pub receipts: i64,
    /// Verified captures without a complete plan.
    pub unclassified: i64,
    /// Missing captures with unprovable enrollment membership.
    pub ambiguous: i64,
    /// Byte collisions preserved without overwriting accepted evidence.
    pub quarantined: i64,
}

impl Totals {
    /// Verified receipts with a complete plan, counted once regardless of slot count.
    #[must_use]
    pub fn classified(&self) -> i64 {
        self.receipts - self.unclassified - self.ambiguous
    }
}

/// A committed page acknowledgement. Lost acknowledgements replay safely.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Number of newly inserted records (not attempts or classified slots).
    Committed(usize),
    /// Changed evidence for an existing identity; cursor did not move.
    Quarantined,
}

/// Private durable sink. A caller drives at most one bounded flight at a time.
/// There is deliberately no background launcher, pruning or runtime setter.
pub struct Ledger {
    conn: Connection,
    binding: Binding,
}

#[derive(Debug)]
struct Record {
    position: Position,
    payload: Vec<u8>,
    kind: &'static str,
    context: Option<classification::Context>,
}

#[derive(Debug)]
struct Page {
    start: Position,
    records: Vec<Record>,
}

impl Ledger {
    /// Open/reopen an explicit private fixture sink, independent of the source.
    /// Existing files must be owned and private on Unix; symlinks are refused.
    /// This persists scope, not a live authenticated enrollment boundary.
    ///
    /// # Errors
    /// Refuses bad bindings, unsafe files, scope drift or capacity exhaustion.
    pub fn open(path: &Path, binding: Binding) -> Result<Self> {
        if binding.generation == 0
            || binding.generation > i64::MAX as u64
            || binding.store_id.is_empty()
            || binding.log_epoch.is_empty()
            || binding.store_id.len() + binding.log_epoch.len() > 2048
            || binding.source_revision.len() != 40
            || !binding
                .source_revision
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(refuse("binding"));
        }
        let fresh = private_file(path)?;
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(std::time::Duration::ZERO)?;
        let application: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        if !fresh && application != 0x51534c31 {
            return Err(refuse("not a shadow ledger"));
        }
        if fresh {
            conn.pragma_update(None, "application_id", 0x51534c31)?;
        }

        conn.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS scope(id INTEGER PRIMARY KEY CHECK(id=1), binding BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS records(tx INTEGER NOT NULL, nonce TEXT PRIMARY KEY,
                payload BLOB NOT NULL, kind TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS cursor(id INTEGER PRIMARY KEY CHECK(id=1), tx INTEGER NOT NULL, nonce TEXT NOT NULL);
            INSERT OR IGNORE INTO cursor VALUES(1,0,'');
            CREATE TABLE IF NOT EXISTS totals(id INTEGER PRIMARY KEY CHECK(id=1), receipts INTEGER NOT NULL,
                unclassified INTEGER NOT NULL, ambiguous INTEGER NOT NULL);
            INSERT OR IGNORE INTO totals VALUES(1,0,0,0);
            CREATE TABLE IF NOT EXISTS quarantine(nonce TEXT NOT NULL, digest BLOB NOT NULL,
                PRIMARY KEY(nonce,digest));")?;
        let page_size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        if !(512..=65536).contains(&page_size) {
            return Err(refuse("page size"));
        }
        conn.pragma_update(None, "max_page_count", MAX_SINK_BYTES / page_size)?;
        let max_pages: i64 = conn.query_row("PRAGMA max_page_count", [], |r| r.get(0))?;
        if max_pages > MAX_SINK_BYTES / page_size {
            return Err(refuse("existing sink exceeds capacity"));
        }
        let bytes = serde_json::to_vec(&binding).map_err(|_| refuse("binding encoding"))?;
        conn.execute("INSERT OR IGNORE INTO scope VALUES(1,?1)", [&bytes])?;
        let retained: Vec<u8> =
            conn.query_row("SELECT binding FROM scope WHERE id=1", [], |r| r.get(0))?;
        if retained != bytes {
            return Err(refuse("scope drift"));
        }
        Ok(Self { conn, binding })
    }

    /// Read only committed aggregate state. Never infer attempts from this.
    ///
    /// # Errors
    /// Reports sink I/O or corruption; never substitutes zero.
    pub fn totals(&self) -> Result<Totals> {
        let mut totals = self.conn.query_row(
            "SELECT receipts,unclassified,ambiguous FROM totals WHERE id=1",
            [],
            |r| {
                Ok(Totals {
                    receipts: r.get(0)?,
                    unclassified: r.get(1)?,
                    ambiguous: r.get(2)?,
                    quarantined: 0,
                })
            },
        )?;
        totals.quarantined = self
            .conn
            .query_row("SELECT COUNT(*) FROM quarantine", [], |r| r.get(0))?;
        Ok(totals)
    }

    /// Read the durable source scan position, not a completeness certificate.
    ///
    /// # Errors
    /// Reports sink corruption or I/O.
    pub fn position(&self) -> Result<Position> {
        Ok(self
            .conn
            .query_row("SELECT tx,nonce FROM cursor WHERE id=1", [], |r| {
                Ok(Position {
                    tx: r.get(0)?,
                    nonce: r.get(1)?,
                })
            })?)
    }

    /// Verify up to 64 retained positive-data receipts in one bounded source
    /// snapshot, close it, then atomically persist records/gaps/cursor/totals.
    /// Supplied captures are borrowed: a failed sink write never consumes them.
    /// A coalesced wake does not limit delivery to one receipt. No-data receipts
    /// and pre-handoff refusals are outside this cursor's population. A caller
    /// acknowledges only captures at/below the persisted position, retaining
    /// any later captures for the next flight.
    ///
    /// # Errors
    /// Refuses source drift, missing index/history, oversized/invalid receipts,
    /// generation mismatch, timeout, sink races/capacity or corruption.
    pub fn consume(&mut self, store: &Store, captures: &[&Capture]) -> Result<Outcome> {
        if !store.conn.is_autocommit() {
            return Err(refuse("independent source transaction required"));
        }
        let page = source::read(store, &self.binding, self.position()?, captures)?;
        self.commit(&page)
    }

    fn commit(&mut self, page: &Page) -> Result<Outcome> {
        let transaction = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = transaction.query_row("SELECT tx,nonce FROM cursor WHERE id=1", [], |r| {
            Ok(Position {
                tx: r.get(0)?,
                nonce: r.get(1)?,
            })
        })?;
        if current != page.start {
            return Err(refuse("cursor race"));
        }
        for record in &page.records {
            let prior: Option<Vec<u8>> = transaction
                .query_row(
                    "SELECT payload FROM records WHERE nonce=?1",
                    [&record.position.nonce],
                    |r| r.get(0),
                )
                .optional()?;
            if prior.is_some_and(|p| p != record.payload) {
                transaction.execute(
                    "INSERT OR IGNORE INTO quarantine VALUES(?1,?2)",
                    params![
                        record.position.nonce,
                        Sha256::digest(&record.payload).as_slice()
                    ],
                )?;
                transaction.commit()?;
                return Ok(Outcome::Quarantined);
            }
        }
        let mut inserted = 0;
        let mut unclassified = 0;
        let mut ambiguous = 0;
        for record in &page.records {
            let added = transaction.execute(
                "INSERT OR IGNORE INTO records VALUES(?1,?2,?3,?4)",
                params![
                    record.position.tx,
                    record.position.nonce,
                    record.payload,
                    record.kind
                ],
            )?;
            inserted += added;
            match record.kind {
                "ambiguous-missing-capture" => ambiguous += added,
                "classified" => {}
                _ => unclassified += added,
            }
        }
        // Recompute only this bounded page's insert deltas, never an in-memory
        // aggregate before a fallible durable insert.
        if inserted > 0 {
            transaction.execute("UPDATE totals SET receipts=receipts+?1,unclassified=unclassified+?2,ambiguous=ambiguous+?3 WHERE id=1",
                params![i64::try_from(inserted).map_err(|_| refuse("row count"))?, i64::try_from(unclassified).map_err(|_| refuse("row count"))?, i64::try_from(ambiguous).map_err(|_| refuse("row count"))?])?;
        }
        if let Some(last) = page.records.last().filter(|r| r.position > page.start) {
            transaction.execute(
                "UPDATE cursor SET tx=?1,nonce=?2 WHERE id=1",
                params![last.position.tx, last.position.nonce],
            )?;
        }
        #[cfg(test)]
        tests::crash_point("before");
        transaction.commit()?;
        #[cfg(test)]
        tests::crash_point("after");
        Ok(Outcome::Committed(inserted))
    }
}

fn private_file(path: &Path) -> Result<bool> {
    use std::fs::OpenOptions;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    #[cfg(unix)]
    {
        let parent =
            std::fs::symlink_metadata(path.parent().ok_or_else(|| refuse("private directory"))?)
                .map_err(|_| refuse("private directory unavailable"))?;
        if !parent.is_dir()
            || parent.mode() & 0o077 != 0
            || parent.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(refuse("private owned directory required"));
        }
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    match options.open(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta =
                std::fs::symlink_metadata(path).map_err(|_| refuse("private file unavailable"))?;
            if !meta.is_file() {
                return Err(refuse("private regular file required"));
            }
            #[cfg(unix)]
            {
                if meta.nlink() != 1
                    || meta.mode() & 0o077 != 0
                    || meta.uid() != rustix::process::geteuid().as_raw()
                {
                    return Err(refuse("private owned file required"));
                }
            }
            Ok(false)
        }
        Err(_) => Err(refuse("private file creation")),
    }
}

#[cfg(test)]
pub(super) mod qualification;
