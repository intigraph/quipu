//! Durable edges of offline preparation. Both intent and completion use the
//! destination SQLite journal/WAL: no separate JSON rename can outrun data.
use super::*;
use crate::{Op, Value};
use std::collections::BTreeMap;

impl Store {
    pub(in crate::store) fn read_prepare(&self) -> Result<Option<Plan>> {
        let Some(document) = self.prepare_document()? else {
            return Ok(None);
        };
        let plan = self.decode_prepare(&document)?;
        plan.verify()?;
        self.prepare_pin_unchanged(&plan.status)?;
        Ok(Some(plan))
    }

    /// The journal row: a whole legacy document or the manifest of its pages.
    pub(super) fn prepare_document(&self) -> Result<Option<String>> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1 COLLATE NOCASE)",
            [TABLE],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let size: i64 = self.conn.query_row(
            "SELECT length(CAST(document AS BLOB)) FROM graph_set_prepare WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        if size > MAX_BYTES as i64 {
            return Err(refused("journal exceeds byte bound"));
        }
        let document = self.conn.query_row(
            "SELECT document FROM graph_set_prepare WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        Ok(Some(document))
    }

    pub(super) fn prepare_pin_unchanged(&self, status: &Status) -> Result<()> {
        if FilePin::read(self)? != status.destination {
            return Err(refused(
                "destination file identity or ownership epoch changed",
            ));
        }
        Ok(())
    }

    fn put_prepare(&self, plan: &Plan) -> Result<()> {
        self.write_prepare_chunks(plan)
    }

    /// Hold the cooperating writer lease exclusively for each durable edge.
    /// A failed upgrade consumes no writes; callers must drop that handle.
    fn prepare_exclusive(&self) -> Result<()> {
        if !self.conn.is_autocommit() {
            return Err(refused(
                "preparation requires its own durable transaction boundary",
            ));
        }
        super::super::ownership_startup::require_unenrolled(&self.conn)?;
        self.require_ownership()?;
        self.writer_lease
            .as_ref()
            .ok_or_else(|| refused("disk writer lease required"))?
            .claim_exclusive()?;
        Ok(())
    }

    /// Persist the complete sealed intent before any member import. A crash
    /// immediately after this edge can be resumed without contacting legacy.
    pub fn begin_graph_set_prepare(&mut self, plan: &Plan) -> Result<Status> {
        plan.journal_size(chunks::TOTAL_BYTES)?;
        plan.verify()?;
        if plan.status.phase != Phase::Intent || FilePin::read(self)? != plan.status.destination {
            return Err(refused("intent does not pin this fresh destination"));
        }
        self.prepare_exclusive()?;
        self.prepare_transaction(|s| {
            s.prepare_empty()?;
            s.put_prepare(plan)?;
            if plan.substring_index {
                // Recovery never opens the source again. The index, complete
                // over no facts, is the durable record that the owner needs it.
                s.initialize_substring_index()?;
            }
            Ok(plan.status.clone())
        })
    }

    /// Read the journal and re-prove completed member digests. No writable
    /// admission is implied; enrollment evidence is deliberately separate.
    pub fn graph_set_prepare_status(&self) -> Result<Option<Status>> {
        self.conn.execute_batch("SAVEPOINT quipu_set_status")?;
        let result = (|| {
            let Some(plan) = self.read_prepare()? else {
                return Ok(None);
            };
            if plan.status.phase == Phase::AwaitingAdmission {
                self.prove_prepare(&plan)?;
            }
            Ok(Some(plan.status))
        })();
        self.conn.execute_batch("RELEASE quipu_set_status")?;
        result
    }

    /// Resume an intent atomically to all-prepared, or abandon it without
    /// changing legacy, removing fences, publishing routes or deleting data.
    /// `catalog_bytes` must be the very same planning catalog as the intent.
    /// This offline recovery refuses after enrollment, even for aborts.
    pub fn recover_graph_set_prepare(
        &mut self,
        catalog_bytes: &[u8],
        abort: bool,
    ) -> Result<Status> {
        self.prepare_exclusive()?;
        self.prepare_transaction(|s| {
            let mut plan = s
                .read_prepare()?
                .ok_or_else(|| refused("no set intent to recover"))?;
            if plan.status.catalog_sha256 != hex::encode(Sha256::digest(catalog_bytes)) {
                return Err(refused(
                    "planning catalog changed; refusing partial/stale recovery",
                ));
            }
            if abort {
                plan.status.phase = Phase::Abandoned;
            } else {
                let substring = s.substring_progress()?.is_some();
                match plan.status.phase {
                    Phase::Abandoned => return Err(refused("abandoned intent cannot be resumed")),
                    Phase::AwaitingAdmission => s.prove_prepare(&plan)?,
                    Phase::Intent => {
                        let any: bool =
                            s.conn
                                .query_row("SELECT EXISTS(SELECT 1 FROM facts)", [], |r| {
                                    r.get(0)
                                })?;
                        if any {
                            return Err(refused("unrecorded writes after intent; refusing import"));
                        }
                        if substring {
                            s.drop_substring_index()?; // Built in bulk below.
                        }
                        for (member, rows) in plan.status.members.iter().zip(&plan.facts) {
                            s.import_prepared_member(member, rows, &plan.status.prepared_at)?;
                        }
                        s.prove_prepare(&plan)?;
                        plan.status.phase = Phase::AwaitingAdmission;
                    }
                }
                // Enrollment freezes the schema, so this is the last moment for
                // the mirror that `[quipu.search] compact_vectors` needs.
                // Repeating the recovery adds it to an older prepared file.
                s.install_compact_vectors()?;
                // The same holds for the index that composed reads can require
                // in every mounted file.
                if substring && !s.substring_index_ready()? {
                    s.rebuild_substring_index()?;
                }
            }
            s.put_prepare(&plan)?;
            Ok(plan.status)
        })
    }

    /// Validate an offline recovery without taking a writer lease or changing
    /// the journal. Abandonment retains changed candidate data; resumption
    /// requires the sealed cut. Enrollment always refuses offline recovery.
    pub fn preview_graph_set_prepare_recovery(
        &self,
        catalog_bytes: &[u8],
        abort: bool,
    ) -> Result<Status> {
        super::super::ownership_startup::require_unenrolled(&self.conn)?;
        self.require_ownership()?;
        let plan = self
            .read_prepare()?
            .ok_or_else(|| refused("no set intent to recover"))?;
        if plan.status.catalog_sha256 != hex::encode(Sha256::digest(catalog_bytes)) {
            return Err(refused(
                "planning catalog changed; refusing partial/stale recovery",
            ));
        }
        if !abort {
            match plan.status.phase {
                Phase::Abandoned => return Err(refused("abandoned intent cannot be resumed")),
                Phase::AwaitingAdmission => self.prove_prepare(&plan)?,
                Phase::Intent => {
                    let any: bool =
                        self.conn
                            .query_row("SELECT EXISTS(SELECT 1 FROM facts)", [], |r| r.get(0))?;
                    if any {
                        return Err(refused("unrecorded writes after intent; refusing import"));
                    }
                }
            }
        }
        Ok(plan.status)
    }

    fn import_prepared_member(&mut self, member: &Member, rows: &[Fact], at: &str) -> Result<()> {
        self.graph_create_recorded(&member.graph, at, Some("offline graph-set preparation"))?;
        let g = self
            .committed_graph_id(&member.graph)?
            .ok_or_else(|| refused("missing member"))?;
        let mut sources: BTreeMap<Option<&str>, Vec<super::super::Datum>> = BTreeMap::new();
        for row in rows {
            let fact = row.unseal()?;
            let datum = super::super::Datum {
                entity: self.intern(&fact.fact.subject)?,
                attribute: self.intern(&fact.fact.predicate)?,
                value: match fact.fact.object {
                    Ok(iri) => Value::Ref(self.intern(&iri)?),
                    Err(value) => value,
                },
                valid_from: fact.fact.valid_from,
                valid_to: None,
                op: Op::Assert,
            };
            sources
                .entry(row.source.as_deref())
                .or_default()
                .push(datum);
        }
        for (source, datums) in sources {
            self.transact_to_graph_scoped(&datums, at, None, source, g, source)?;
        }
        Ok(())
    }

    fn prove_prepare(&self, plan: &Plan) -> Result<()> {
        for member in &plan.status.members {
            let actual = self.export_routed_graph(&member.graph)?;
            if actual.len() != member.count
                || graph_multiset_sha256(&member.graph, &actual) != member.multiset_sha256
            {
                return Err(refused("destination no longer equals sealed current state"));
            }
        }
        // No facts outside the exact membership may have appeared.
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM facts WHERE op=1 AND valid_to IS NULL",
            [],
            |r| r.get(0),
        )?;
        let expected = i64::try_from(plan.status.members.iter().map(|m| m.count).sum::<usize>())
            .map_err(refused)?;
        if count != expected {
            return Err(refused("destination contains facts outside the sealed set"));
        }
        Ok(())
    }

    fn prepare_transaction<T>(&mut self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("SAVEPOINT quipu_set_prepare")?;
        let result = (|| {
            self.conn
                .execute("UPDATE transactions SET id=id WHERE 0", [])?;
            let value = f(self)?;
            self.ensure_ownership_writable()?;
            Ok(value)
        })();
        match result {
            Ok(value) => {
                super::super::release::release(&self.conn, "quipu_set_prepare")?;
                Ok(value)
            }
            Err(error) => {
                super::super::release::rollback_release(&self.conn, "quipu_set_prepare")?;
                self.read_model.borrow_mut().clear();
                self.term_cache.borrow_mut().clear_persistent();
                Err(error)
            }
        }
    }
}
