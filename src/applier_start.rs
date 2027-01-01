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
    /// The source this replica holds. Applied progress anchors it; before any
    /// applied transaction, verified coverage does. On a bound relay
    /// ([`Self::bind_relay`]) the pinned key signed both: coverage and stream
    /// transactions are verified, and unsigned frames are refused.
    #[must_use]
    pub fn held(&self) -> Option<&Source> {
        self.progress
            .as_ref()
            .map(|p| &p.source)
            .or(self.stream.covered())
    }

    /// A bound relay takes data only from the signed stream. The unsigned
    /// change feed and as-of shares would set a source nobody verified.
    pub(super) fn refuse_unsigned(&mut self, event: &str) -> Option<Outcome> {
        let unsigned = event == "quipu.changes"
            || event.starts_with("quipu.changes.")
            || event.starts_with("quipu.asof");
        if self.stream.pinned_store.is_none() || !unsigned {
            return None;
        }
        self.chunk = None;
        self.end_session();
        Some(super::refused("a relay accepts only signed stream frames"))
    }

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
        match self.held() {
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
