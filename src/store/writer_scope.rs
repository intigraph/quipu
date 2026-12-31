//! Protected local write grants and an authority/data commit barrier.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::Store;
use crate::stored_grant::StoredGrant;
use crate::writer_scope::{Capability, GraphInstance, WriteGrant, WriteOperation, denied};
use crate::{Error, Result};

impl Store {
    /// Only MISSING instance rows are inserted: a BEFORE INSERT trigger (the
    /// routed-graph fence) fires even for a row `OR IGNORE` would skip, so
    /// re-offering existing rows on every open refused a fenced legacy file.
    pub(super) fn migrate_writer_scope(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS writer_graph_instances (
                 g INTEGER PRIMARY KEY, generation TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS writer_grants (
                 id TEXT PRIMARY KEY, revision INTEGER NOT NULL, payload TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS writer_grant_initializations (
                 id TEXT PRIMARY KEY, route_binding TEXT NOT NULL);
             INSERT OR IGNORE INTO writer_graph_instances(g,generation)
                 SELECT g,lower(hex(randomblob(32))) FROM graphs
                 WHERE g NOT IN (SELECT g FROM writer_graph_instances);
             CREATE TRIGGER IF NOT EXISTS writer_graph_insert AFTER INSERT ON graphs BEGIN
                 INSERT OR REPLACE INTO writer_graph_instances VALUES(NEW.g,lower(hex(randomblob(32))));
             END;
             CREATE TRIGGER IF NOT EXISTS writer_graph_delete AFTER DELETE ON graphs BEGIN
                 DELETE FROM writer_graph_instances WHERE g=OLD.g;
             END;
             CREATE TRIGGER IF NOT EXISTS writer_graph_update AFTER UPDATE ON graphs BEGIN
                 DELETE FROM writer_graph_instances WHERE g=OLD.g;
                 INSERT OR REPLACE INTO writer_graph_instances VALUES(NEW.g,lower(hex(randomblob(32))));
             END;
             COMMIT;",
        )?;
        Ok(())
    }

    /// Actual-target backstop for adapters before term interning.
    pub fn check_writer_scope(&self, graph: i64) -> Result<()> {
        crate::writer_scope::check(self, graph)
    }

    /// Owner-local observation for an enrollment packet. Does not mint a pin
    /// on lookup, accept ROOT, or treat an attached/overlay graph as local.
    pub fn writer_graph_instance(&self, iri: &str) -> Result<GraphInstance> {
        if iri == crate::schema::ROOT_GRAPH_IRI {
            return Err(denied());
        }
        let g = self
            .committed_graph_id(iri)?
            .filter(|g| *g != 0)
            .ok_or_else(denied)?;
        let pin: String = self.conn.query_row(
            "SELECT i.generation FROM main.writer_graph_instances i JOIN main.graphs r ON r.g=i.g WHERE i.g=?1 AND r.source IS NULL AND COALESCE(r.lifecycle,'') != 'frozen'",
            [g], |r| r.get(0),
        ).optional()?.ok_or_else(denied)?;
        let store_id = self.store_id()?;
        // Store ids name lineage; explicit adoption changes the local epoch.
        // A copied/adopted file must not silently reuse its old machine grant.
        let generation = format!(
            "{:x}",
            Sha256::digest(format!(
                "writer-graph-instance-v1\0{store_id}\0{}\0{pin}",
                self.log_epoch()?
            ))
        );
        Ok(GraphInstance {
            store_id,
            graph: iri.into(),
            generation,
        })
    }

    /// Trusted local enrollment API, deliberately absent from RDF/HTTP/MCP.
    /// The same BEGIN IMMEDIATE barrier is held by scoped data commits: once
    /// this call returns, an older capability cannot commit afterward.
    pub fn writer_grant_apply(&self, grant: &WriteGrant) -> Result<()> {
        self.writer_grant_install(grant, None).map(|_| ())
    }

    /// Trusted startup enrollment on the already admitted owner handle. An
    /// identical persisted revision is restart-safe; changed payloads still
    /// require a strictly newer revision. Returns true only for a new commit.
    /// Deliberately absent from HTTP/RDF/MCP and unavailable to scoped callers.
    /// Whether `grant` is byte-for-byte the stored grant with its id: `None`
    /// when no grant with that id is stored. Read-only; used by startup to
    /// tell an expired packet that matches the stored (therefore also expired)
    /// grant from a packet that disagrees with stored authority.
    pub(crate) fn writer_grant_matches_stored(&self, grant: &WriteGrant) -> Result<Option<bool>> {
        let stored: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT revision,payload FROM writer_grants WHERE id=?1",
                [&grant.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((revision, payload)) = stored else {
            return Ok(None);
        };
        let stored: serde_json::Value = serde_json::from_str(&payload).map_err(|_| denied())?;
        let offered = serde_json::to_value(grant).map_err(|_| denied())?;
        Ok(Some(revision == grant.revision as i64 && stored == offered))
    }

    pub fn writer_grant_initialize(&self, grant: &WriteGrant, route_binding: &str) -> Result<bool> {
        if route_binding.is_empty() || route_binding.len() > 4096 {
            return Err(denied());
        }
        // Startup runs before the owner mailbox supplies its normal operation
        // scope. Keep the admitted lineage latch through the actual grant
        // COMMIT; calling the SQL transaction alone cannot satisfy that fence.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(fence) = &self.ownership_fence {
            let permit = super::ownership_scope::CommitPermit::acquire(fence)?;
            return permit.commit(|| self.writer_grant_install(grant, Some(route_binding)));
        }
        self.writer_grant_install(grant, Some(route_binding))
    }

    fn writer_grant_install(
        &self,
        grant: &WriteGrant,
        route_binding: Option<&str>,
    ) -> Result<bool> {
        self.ensure_ownership_writable()?;
        if crate::writer_scope::is_scoped_request() {
            return Err(denied());
        }
        grant.validate()?;
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| {
            if grant.instance.store_id != self.store_id()? {
                return Err(denied());
            }
            // Withdrawal must still work after graph recreation or deletion.
            if !grant.revoked
                && self.writer_graph_instance(&grant.instance.graph)? != grant.instance
            {
                return Err(denied());
            }
            let previous: Option<i64> = self
                .conn
                .query_row(
                    "SELECT revision FROM writer_grants WHERE id=?1",
                    [&grant.id],
                    |r| r.get(0),
                )
                .optional()?;
            let old_binding: Option<String> = self
                .conn
                .query_row(
                    "SELECT route_binding FROM writer_grant_initializations WHERE id=?1",
                    [&grant.id],
                    |r| r.get(0),
                )
                .optional()?;
            if route_binding.is_some()
                && let Some(revision) = &previous
            {
                let payload: String = self.conn.query_row(
                    "SELECT payload FROM writer_grants WHERE id=?1",
                    [&grant.id],
                    |r| r.get(0),
                )?;
                let stored: serde_json::Value =
                    serde_json::from_str(&payload).map_err(|_| denied())?;
                let offered = serde_json::to_value(grant).map_err(|_| denied())?;
                if *revision == grant.revision as i64
                    && stored == offered
                    && old_binding.as_deref() == route_binding
                {
                    return Ok(false);
                }
            }
            let previous = previous
                .map(u64::try_from)
                .transpose()
                .map_err(|_| denied())?;
            if previous.is_some_and(|r| grant.revision <= r) {
                return Err(denied());
            }
            self.conn.execute(
                "INSERT INTO writer_grants VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,payload=excluded.payload",
                params![grant.id, grant.revision as i64, serde_json::to_string(grant).map_err(|_| denied())?],
            )?;
            if let Some(binding) = route_binding {
                self.conn.execute("INSERT INTO writer_grant_initializations VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET route_binding=excluded.route_binding", params![grant.id,binding])?;
            } else {
                // A separate trusted update invalidates initializer replay evidence.
                self.conn.execute(
                    "DELETE FROM writer_grant_initializations WHERE id=?1",
                    [&grant.id],
                )?;
            }
            Ok(true)
        })();
        match result {
            Ok(applied) => {
                let committed =
                    crate::store::release::settle(&self.conn, self.conn.execute_batch("COMMIT"));
                if committed.is_err() {
                    let _ = self.conn.execute_batch("ROLLBACK");
                }
                committed.map(|()| applied).map_err(Error::from)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// Execute the legacy server's update under its writer grants. For an
    /// enrolled primary, hold the lineage latch through the outer SQL commit,
    /// just as the routed owner's mailbox does for its own updates.
    pub fn with_legacy_update<T, E: From<Error>>(
        &mut self,
        graphs: &BTreeSet<String>,
        work: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        #[cfg(all(unix, feature = "ownership-witness-s3"))]
        if self
            .ownership_fence
            .as_ref()
            .is_some_and(|f| f.admitted().is_some())
        {
            return self.ownership_operation(|store| {
                Ok(store.with_writer_scope(WriteOperation::Update, graphs, work))
            })?;
        }
        self.with_writer_scope(WriteOperation::Update, graphs, work)
    }

    /// Authorize the ENTIRE statically declared target set before work. The
    /// outer SQLite transaction serializes grants, generation and data across
    /// processes, not merely across this listener's mutex. Every inner graph
    /// transaction also checks the owned capability. No lease/cache fallback.
    pub fn with_writer_scope<T, E: From<Error>>(
        &mut self,
        operation: WriteOperation,
        graphs: &BTreeSet<String>,
        work: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        if !crate::writer_scope::is_scoped_request() {
            return work(self);
        }
        self.ensure_ownership_writable()?;
        if !self.conn.is_autocommit() {
            return Err(denied().into());
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(Error::from)?;
        let mut audit = None;
        let mut work_succeeded = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let capability = self.writer_capability(operation, graphs)?;
            audit = Some(capability.audit.clone());
            let ids: Vec<_> = capability.instances.keys().copied().collect();
            crate::writer_scope::scoped(capability, || {
                let result = work(self)?;
                work_succeeded = true;
                // Expiry, identity and registry are rechecked before the ONE
                // outer commit, including no-op conditional updates.
                for graph in ids {
                    crate::writer_scope::check_capability(self, graph)?;
                }
                {
                    let _phase =
                        crate::episode_profile::phase(crate::episode_profile::Phase::Commit);
                    crate::store::release::settle(&self.conn, self.conn.execute_batch("COMMIT"))
                        .map_err(Error::from)?;
                }
                Ok(result)
            })
        }));
        let deferred =
            audit.map(|audit| std::mem::take(&mut *audit.lock().expect("scope audit poisoned")));
        match result {
            Ok(Ok(value)) => {
                if let Some(audit) = deferred {
                    audit.flush(self);
                }
                Ok(value)
            }
            failed => {
                let _ = self.conn.execute_batch("ROLLBACK");
                self.term_cache.borrow_mut().clear_persistent();
                self.read_model.borrow_mut().clear();
                self.policy_registry = None;
                self.clear_pending_write_events();
                let _ = self.take_deferred_embed();
                // As on a failed ordinary COMMIT, do not publish a satisfied
                // verdict for a write whose final authorization/commit failed.
                if work_succeeded || failed.is_err() {
                    self.pending_verdicts.clear();
                    self.pending_requests.clear();
                    self.pending_quarantine = None;
                }
                if let Some(audit) = deferred {
                    audit.flush(self);
                }
                match failed {
                    Ok(Err(e)) => Err(e),
                    Err(p) => std::panic::resume_unwind(p),
                    _ => unreachable!(),
                }
            }
        }
    }

    /// Read-only admission check for adapters that must refuse before they
    /// consume an ID (aegis-4qv.9.1). Unscoped requests pass unchanged; the
    /// capability itself is installed only by `with_writer_scope`.
    pub fn check_writer_capability(
        &self,
        op: WriteOperation,
        graphs: &BTreeSet<String>,
    ) -> Result<()> {
        if !crate::writer_scope::is_scoped_request() {
            return Ok(());
        }
        self.writer_capability(op, graphs).map(|_| ())
    }

    fn writer_capability(
        &self,
        op: WriteOperation,
        graphs: &BTreeSet<String>,
    ) -> Result<Capability> {
        let identity = crate::transaction_auth::current_identity().ok_or_else(denied)?;
        let credential_id = identity.credential_id.ok_or_else(denied)?;
        let now = crate::time::epoch_secs();
        let mut cas =
            (op == WriteOperation::Cas).then(crate::writer_scope::cas::Authority::default);
        if cas.is_some() && graphs.len() != 1 {
            return Err(denied());
        }
        let mut eligible = BTreeMap::new();
        // The primary key retains just the current revision. Never infer
        // identity from a payload that may describe a different grant.
        let mut blocked = BTreeSet::new();
        let mut statement = self
            .conn
            .prepare("SELECT id,revision,payload FROM writer_grants")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            // Step 1, trust: ID and revision come from their columns alone.
            let id = row.get_ref(0)?.as_str().map_err(|_| denied())?;
            if id.is_empty() || id.len() > 128 {
                return Err(denied());
            }
            let revision = row.get_ref(1)?.as_i64().map_err(|_| denied())?;
            if revision <= 0 {
                return Err(denied());
            }
            // Step 2, content: nothing in this value can end the scan.
            let stored = StoredGrant::read(
                row.get_ref(2)?,
                |raw| raw.as_str().ok().map(Cow::Borrowed),
                WriteGrant::validate,
            );
            // A readable record that names another key leaves no ID to trust,
            // whatever else is wrong with it.
            if let Some(record) = stored.record()
                && (record.id != id || i64::try_from(record.revision).ok() != Some(revision))
            {
                return Err(denied());
            }
            let StoredGrant::Valid(grant) = stored else {
                blocked.insert(id.to_owned());
                continue;
            };
            // A stored grant covers one graph. Validate that grant on its own;
            // the final loop below still requires coverage of EVERY target.
            let granted = BTreeSet::from([grant.instance.graph.clone()]);
            if graphs.contains(&grant.instance.graph)
                && grant.permits(&identity.principal, &granted, now)
                && grant.credential_id == credential_id
                && grant.operations.iter().any(|held| held.admits(op))
                && grant.instance.store_id == self.store_id()?
                && self
                    .writer_graph_instance(&grant.instance.graph)
                    .ok()
                    .as_ref()
                    == Some(&grant.instance)
            {
                if let Some(cas) = &mut cas {
                    cas.include(grant.cas_scope);
                }
                let entry = eligible.entry(grant.instance.graph.clone()).or_insert((
                    grant.instance,
                    grant.valid_until,
                    Vec::new(),
                    Some(Vec::new()),
                ));
                entry.1 = entry.1.min(grant.valid_until);
                if let Some(scope) = grant.mint_scope {
                    entry.2.push(scope);
                }
                // A graph stays append-restricted only while EVERY matching
                // grant is append-scoped; one full grant lifts it.
                match (grant.append_scope, entry.3.as_mut()) {
                    (Some(scope), Some(scopes)) => {
                        scopes.push(scope);
                    }
                    (Some(_), None) => {}
                    (None, _) => entry.3 = None,
                }
            }
        }
        crate::metrics::refusals::BlockedGrants::Write.observe(&blocked);
        if graphs.is_empty() || graphs.len() > 64 {
            return Err(denied());
        }
        let mut instances = BTreeMap::new();
        let mut expires = u64::MAX;
        let mut mint_scopes = BTreeMap::new();
        let mut append_scopes = BTreeMap::new();
        for graph in graphs {
            let (instance, expiry, mint_scope, append_scope) =
                eligible.get(graph).ok_or_else(denied)?;
            let g = self.committed_graph_id(graph)?.ok_or_else(denied)?;
            instances.insert(g, instance.clone());
            expires = expires.min(*expiry);
            if !mint_scope.is_empty() {
                mint_scopes.insert(g, mint_scope.clone());
            }
            if let Some(scopes) = append_scope.as_ref().filter(|s| !s.is_empty()) {
                append_scopes.insert(g, scopes.clone());
            }
        }
        Ok(Capability {
            principal: identity.principal,
            credential_id,
            instances,
            expires,
            authorized_at: now,
            audit: Default::default(),
            mint_scopes,
            append_scopes,
            cas,
        })
    }
}

#[cfg(test)]
mod tests;
