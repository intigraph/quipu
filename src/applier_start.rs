//! Which stores may become a replica. A replica must equal its source at its
//! cursor, so it starts with no facts of its own (or from a verified
//! bootstrap, which refuses a store holding facts on its own).

use super::{Applier, Outcome, Source};
use crate::error::Result;
use crate::store::Store;

impl Applier {
    /// Why `store` cannot become a new replica, or `None` when it can: it
    /// already follows a source, or it holds no facts (shapes and settings are
    /// not facts). Local facts with no cursor would be mixed into the replica,
    /// which would then equal no source while claiming to.
    ///
    /// # Errors
    /// [`Error::Sqlite`] if the store cannot be read.
    pub fn new_replica_refusal(store: &Store) -> Result<Option<String>> {
        let follows: bool = store.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master \
             WHERE type = 'table' AND name = 'replica_progress')",
            [],
            |r| r.get(0),
        )?;
        if follows
            && store
                .conn
                .query_row("SELECT EXISTS (SELECT 1 FROM replica_progress)", [], |r| {
                    r.get::<_, bool>(0)
                })?
        {
            return Ok(None);
        }
        let holds_facts: bool =
            store
                .conn
                .query_row("SELECT EXISTS (SELECT 1 FROM facts)", [], |r| r.get(0))?;
        Ok(holds_facts.then(|| {
            "a new replica must start with no facts; this store holds local facts".to_string()
        }))
    }
}

/// Where a replica started from a backup began, and the proof it began from
/// one. The table's presence also closes the store to every writer but the
/// applier, and guard triggers close it to versions that do not know the table
/// (`store::replica_guard`).
const BACKUP_START_DDL: &str = "CREATE TABLE replica_backup_start (\
     id INTEGER PRIMARY KEY CHECK (id = 1), \
     store_id TEXT NOT NULL, log_epoch TEXT NOT NULL, source_tx INTEGER NOT NULL, \
     backup_sha256 TEXT NOT NULL)";

impl Applier {
    /// Record that `store` holds `source` in full up to `source_tx`, so the
    /// feed continues there. Only [`crate::follow_start`] calls this, on a
    /// store it filled from a verified backup and has not published yet. A
    /// store that already has a cursor refuses.
    ///
    /// Local transaction numbers equal the source's up to `source_tx`. One map
    /// row is enough: nothing older is served to a child from here.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn begin_from_backup(
        store: &Store,
        source: &Source,
        source_tx: i64,
        backup_sha256: &str,
    ) -> Result<()> {
        if Self::open(store)?.progress().is_some() {
            return Err(crate::Error::InvalidValue(
                "this store already follows a source".into(),
            ));
        }
        let tx = store.conn.unchecked_transaction()?;
        tx.execute_batch(BACKUP_START_DDL)?;
        let ids = rusqlite::params![source.store_id, source.log_epoch, source_tx, backup_sha256];
        tx.execute(
            "INSERT INTO replica_backup_start VALUES (1, ?1, ?2, ?3, ?4)",
            ids,
        )?;
        tx.execute(
            "INSERT INTO replica_progress (id, store_id, log_epoch, source_tx) \
             VALUES (1, ?1, ?2, ?3)",
            rusqlite::params![source.store_id, source.log_epoch, source_tx],
        )?;
        super::map::record(store, source, source_tx, source_tx)?;
        crate::store::replica_guard::guard_tables(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

impl Applier {
    /// A retained image must contain one whole committed replica boundary.
    /// Transport/session trust is deliberately not part of that image.
    pub(crate) fn snapshot_ready(&self, store: &Store) -> bool {
        self.chunk.is_none()
            && self.share.is_none()
            && self.stopped.is_none()
            && self.logical.is_none()
            && self.logical_trust.is_none()
            && store.conn.is_autocommit()
    }
}

impl Applier {
    /// `None` when the frame's source is this replica's (or the first one).
    pub(super) fn check_source(&self, source: &Source) -> Option<Outcome> {
        if self
            .stream
            .pinned_store
            .as_ref()
            .is_some_and(|s| *s != source.store_id)
        {
            return Some(Outcome::Rebootstrap {
                reason: "unexpected relay source".into(),
            });
        }
        // Applied progress anchors the replica; before any applied
        // transaction, verified coverage does.
        let anchor = self
            .progress
            .as_ref()
            .map(|p| &p.source)
            .or(self.stream.covered());
        match anchor {
            Some(held) if held != source => Some(Outcome::Rebootstrap {
                reason: format!(
                    "source changed from {}/{} to {}/{}",
                    held.store_id, held.log_epoch, source.store_id, source.log_epoch
                ),
            }),
            _ => None,
        }
    }

    /// Bind a relay's persisted cursor to the exact subscription on first use.
    ///
    /// # Errors
    /// Refuses pre-existing unbound progress or a changed subscription.
    pub fn bind_relay(
        &mut self,
        store: &Store,
        source: &str,
        key: &str,
        scope: &str,
    ) -> Result<()> {
        store.as_replica_apply(|| self.bind_relay_admitted(store, source, key, scope))
    }

    fn bind_relay_admitted(
        &mut self,
        store: &Store,
        source: &str,
        key: &str,
        scope: &str,
    ) -> Result<()> {
        store.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS replica_subscription (
            id INTEGER PRIMARY KEY CHECK(id = 1), source TEXT, key TEXT, scope TEXT)",
        )?;
        if self.progress.is_none() && self.coverage().is_none() {
            store.conn.execute(
                "INSERT OR IGNORE INTO replica_subscription VALUES (1,?1,?2,?3)",
                [source, key, scope],
            )?;
        }
        let bound: bool = store.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM replica_subscription
            WHERE source=?1 AND key=?2 AND scope=?3)",
            [source, key, scope],
            |r| r.get(0),
        )?;
        if !bound {
            return Err(crate::Error::InvalidValue(
                "relay subscription changed or unverified, rebuild required".into(),
            ));
        }
        self.stream.pinned_store = Some(source.to_string());
        Ok(())
    }

    /// Follow without the source's shape history. Coverage is then accepted
    /// without a shapes revision, and [`Self::relay_shapes_revision`] is always
    /// `None`: shape coverage is unknown, never claimed.
    pub fn follow_facts_only(&mut self) {
        self.stream.facts_only = true;
        self.stream.shapes_revision = None;
    }

    /// Whether signed coverage reaches every applied fact. This gates a
    /// facts-only relay's reads. Coverage is stored with the facts, so unlike
    /// the shapes revision it outlives the session that proved it.
    #[must_use]
    pub fn relay_facts_covered(&self) -> bool {
        self.progress()
            .is_none_or(|p| Some(p.source_tx) <= self.coverage())
    }

    /// Verify the shape table in the caller's pinned read snapshot.
    ///
    /// # Errors
    /// Returns a store error if the local history cannot be read.
    pub fn relay_shapes_revision(&self, store: &Store) -> Result<Option<String>> {
        let Some(revision) = &self.stream.shapes_revision else {
            return Ok(None);
        };
        if !self.relay_facts_covered() {
            return Ok(None);
        }
        let local = crate::replicate_shapes::revision(store)?;
        Ok(crate::replicate_shapes::matches(&local, revision).then(|| revision.clone()))
    }

    /// Read verified coverage and its optional commit time on the caller's snapshot.
    ///
    /// # Errors
    /// Refuses a stopped applier, ended lineage or mismatched snapshot.
    pub fn relay_position(
        &self,
        store: &Store,
        expected: &str,
    ) -> Result<Option<(i64, Option<String>)>> {
        let rebuild = || crate::Error::InvalidValue("relay rebuild required".into());
        if self.stopped.is_some() {
            return Err(rebuild());
        }
        let Some(source) = self.stream.covered() else {
            return Ok(None);
        };
        if source.store_id != expected || super::map::ended(store, source)? {
            return Err(rebuild());
        }
        let cursor: i64 = store.conn.query_row(
            "SELECT watermark FROM replica_coverage WHERE
            store_id=?1 AND log_epoch=?2",
            [&source.store_id, &source.log_epoch],
            |r| r.get(0),
        )?;
        if Some(cursor) != self.coverage() {
            return Err(rebuild());
        }
        Ok(Some((
            cursor,
            super::map::coverage_time(store, cursor, true)?,
        )))
    }
}
