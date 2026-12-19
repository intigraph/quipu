//! Spent nonces of signed READS, in a file of their own.
//!
//! A signed read spends its nonce before dispatch so only one copy of the
//! request can observe a result. Spending it in the graph database meant an
//! INSERT there, and that database has one SQLite writer: every signed read
//! queued behind whatever graph write held it, an episode commit included.
//! This ledger has its own file and so its own write lock. Nothing else
//! writes to it, so admission waits only for other read spends.
//!
//! Splitting the replay state is safe because the signature binds the method
//! and path, and a route is either a read or a write by method and path alone:
//! a read envelope cannot verify as a write, nor a write envelope as a read.
//! Each class keeps its own `(session, nonce)` uniqueness. The table matches
//! the graph database's `attestation_nonces`, so the same spend and prune
//! statements serve both.

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags};

use crate::error::Result;

/// One writable connection to the ledger file.
pub struct ReadNonceLedger {
    conn: Mutex<Connection>,
}

impl ReadNonceLedger {
    /// The ledger file that belongs to the graph database at `db_path`.
    #[must_use]
    pub fn path_for(db_path: &str) -> String {
        format!("{db_path}.read-nonces")
    }

    /// Open, creating if needed, the ledger at `path`.
    ///
    /// # Errors
    /// The file cannot be opened or its table created.
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // WAL with the default FULL sync: a spend is durable at commit, as it
        // was in the graph database, so a restart cannot re-admit a replay.
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        Self::init(conn)
    }

    /// An in-memory ledger, for stores that have no file.
    ///
    /// # Errors
    /// The table cannot be created.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS attestation_nonces (
                 session           TEXT NOT NULL,
                 nonce             TEXT NOT NULL,
                 consumed_at_epoch INTEGER NOT NULL,
                 PRIMARY KEY (session, nonce)
             );
             CREATE INDEX IF NOT EXISTS idx_attestation_nonce_age
                 ON attestation_nonces(consumed_at_epoch);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Spend a signed read's nonce after
    /// [`crate::Store::recheck_read_binding`] accepted it, recording `Spent`
    /// or the refusal on `pending`.
    ///
    /// # Errors
    /// A replay, an earlier refusal, or a ledger failure.
    pub fn settle(&self, pending: &crate::transaction_auth::PendingAttestation) -> Result<()> {
        let now = crate::time::epoch_secs();
        crate::transaction_auth::spend_with(pending, |session, nonce| {
            self.consume(session, nonce, now)
        })
    }

    fn with_conn<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        work(&self.conn.lock())
    }

    /// Spend `nonce` for `session`: `Ok(true)` now, `Ok(false)` already spent.
    ///
    /// # Errors
    /// The ledger could not record or read back the spend.
    pub fn consume(&self, session: &str, nonce: &str, now_epoch: u64) -> Result<bool> {
        self.with_conn(|conn| super::attestation::consume_nonce_on(conn, session, nonce, now_epoch))
    }

    /// Whether `nonce` is already spent for `session`.
    ///
    /// # Errors
    /// The ledger could not be read.
    pub fn spent(&self, session: &str, nonce: &str) -> Result<bool> {
        use rusqlite::OptionalExtension as _;
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM attestation_nonces WHERE session = ?1 AND nonce = ?2",
                    rusqlite::params![session, nonce],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
    }

    /// Delete at most `limit` spends older than the replay horizon.
    ///
    /// # Errors
    /// The delete failed.
    pub fn prune(&self, now_epoch: u64, allowed_skew_secs: u64, limit: usize) -> Result<usize> {
        self.with_conn(|conn| {
            super::attestation::prune_nonces_on(conn, now_epoch, allowed_skew_secs, limit)
        })
    }
}

#[cfg(test)]
#[path = "read_nonce_ledger_tests.rs"]
mod tests;
