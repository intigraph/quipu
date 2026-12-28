//! Normal transactional admission, staging, rollback and commit.
use super::*;

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transact_to_graph_scoped_checked(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        expected: &[crate::store::conditional::ExpectedValue],
        set: Option<&crate::store::conditional::SetExpectation>,
    ) -> Result<i64> {
        self.transact_to_graph_window_checked(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            expected,
            set,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn transact_to_graph_window_checked(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        expected: &[crate::store::conditional::ExpectedValue],
        set: Option<&crate::store::conditional::SetExpectation>,
        window: Option<crate::store::source_claims::ClaimWindow>,
        window_guard: Option<&crate::store::source_claims::WindowGuard>,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            expected,
            set,
            window,
            window_guard,
            None,
            None,
            None,
        )
    }

    /// Same normal admission/guard pipeline, with an atomic durable batch receipt.
    #[cfg(feature = "owl")]
    pub(crate) fn transact_owl_page(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        graph: i64,
        receipt: (&str, &str),
        source: &str,
    ) -> Result<i64> {
        use rusqlite::OptionalExtension;
        self.ensure_ownership_writable()?;
        let prior: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT digest,tx FROM owl_batch_receipts WHERE batch=?1",
                [receipt.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((digest, tx)) = prior {
            if digest != receipt.1 {
                return Err(crate::Error::InvalidValue(
                    "OWL conflicting batch receipt".into(),
                ));
            }
            return Ok(tx);
        }
        self.transact_with_owl_receipt(
            datums,
            timestamp,
            Some("owl"),
            Some(source),
            graph,
            None,
            &[],
            None,
            None,
            None,
            Some(receipt),
            None,
            None,
        )
    }

    /// Fluent entry shared by the HTTP adapter and native library operations.
    pub(crate) fn append_fluent_native(
        &mut self,
        request: &crate::fluent::writer::Append,
        graph: i64,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            &[],
            &crate::time::now_iso(),
            None,
            Some("quipu:fluent"),
            graph,
            None,
            &[],
            None,
            None,
            None,
            None,
            Some(crate::fluent::writer::NativeWrite::Append(request)),
            None,
        )
    }

    /// Source-only import; new primitive declarations pass the same local gates.
    #[allow(dead_code)]
    pub(crate) fn import_fluent_native(
        &mut self,
        proof: &crate::fluent::source_witness::Proof,
        graph: i64,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            &[],
            &crate::time::now_iso(),
            None,
            Some("quipu:fluent"),
            graph,
            None,
            &[],
            None,
            None,
            None,
            None,
            Some(crate::fluent::writer::NativeWrite::Import(proof)),
            None,
        )
    }

    /// Atomically admit a bounded union of independently witnessed source events.
    #[allow(dead_code)]
    pub(crate) fn import_fluent_batch_native(
        &mut self,
        proofs: &[crate::fluent::source_witness::Proof],
        graph: i64,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            &[],
            &crate::time::now_iso(),
            None,
            Some("quipu:fluent"),
            graph,
            None,
            &[],
            None,
            None,
            None,
            None,
            Some(crate::fluent::writer::NativeWrite::ImportBatch(proofs)),
            None,
        )
    }

    /// Register immutable observable configuration through normal native gates.
    #[allow(dead_code)]
    pub(crate) fn register_observable_native(
        &mut self,
        request: &crate::fluent::registration::Register,
        graph: i64,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            &[],
            &crate::time::now_iso(),
            None,
            Some("quipu:fluent"),
            graph,
            None,
            &[],
            None,
            None,
            None,
            None,
            Some(crate::fluent::writer::NativeWrite::Register(request)),
            None,
        )
    }

    /// Source-only explicit config acceptance; transport never calls this.
    #[allow(dead_code)]
    pub(crate) fn accept_pending_observable_native(
        &mut self,
        request: &crate::fluent::pending_config::Pending,
        approval: &crate::fluent::pending_config::Approval,
        graph: i64,
    ) -> Result<i64> {
        self.transact_with_owl_receipt(
            &[],
            &crate::time::now_iso(),
            None,
            Some("quipu:fluent"),
            graph,
            None,
            &[],
            None,
            None,
            None,
            None,
            Some(crate::fluent::writer::NativeWrite::PendingConfig(
                request, approval,
            )),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn transact_with_owl_receipt(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        expected: &[crate::store::conditional::ExpectedValue],
        set: Option<&crate::store::conditional::SetExpectation>,
        window: Option<crate::store::source_claims::ClaimWindow>,
        window_guard: Option<&crate::store::source_claims::WindowGuard>,
        receipt: Option<(&str, &str)>,
        fluent: Option<crate::fluent::writer::NativeWrite<'_>>,
        knot: Option<&crate::store::knot_completion::Ticket>,
    ) -> Result<i64> {
        let observation_guards =
            crate::write_observation::stage(crate::write_observation::Stage::Guards);
        if let Some(window) = window
            && (window.after < 0
                || window.through <= window.after
                || retract_source.is_none()
                || datums.iter().any(|d| d.op != Op::Retract))
        {
            return Err(crate::Error::InvalidValue(
                "invalid retract-only claim window".into(),
            ));
        }
        // Ownership is revalidated on this handle, before any gate can write an
        // audit row: a handle opened earlier must not outlive invalid ownership.
        self.ensure_ownership_writable()?;
        // Normal graph/authority gates precede the savepoint. Conditional
        // callers share this exact pipeline and its post-rollback evidence.
        self.assert_write_target_allowed(graph, source)?;
        // Authority precedes the savepoint: its refusal survives rollback.
        if let Err(e) = self.enforce_graph_authority_for(graph, datums) {
            let refusal =
                crate::store::events::PendingRefusal::from_error("authority", &e, datums.len());
            self.record_refusal(
                &refusal,
                &self.graph_iri_of(graph),
                actor,
                source,
                timestamp,
            );
            return Err(e);
        }
        // Suspended models cannot answer policy checks from stale pre-state.
        self.set_write_in_progress(true);
        self.conn.execute_batch("SAVEPOINT quipu_transact")?;
        let staged = self
            .check_expected(graph, expected, datums, set)
            .and_then(|()| {
                if window.is_some() {
                    // Serialize the deletion-floor pre-state with its staged
                    // mutation, including claims outside the selected window.
                    self.conn
                        .execute("UPDATE transactions SET id=id WHERE 0", [])?;
                    if let Some(guard) = window_guard {
                        self.check_window_guard(guard)?;
                    }
                    self.enforce_retraction_shapes_window(
                        datums,
                        graph,
                        retract_source,
                        actor,
                        source,
                        window,
                    )
                    .map_err(|e| self.stash_refusal("shacl", e, datums.len()))?;
                }
                self.stage_and_guard_window(
                    datums,
                    timestamp,
                    actor,
                    source,
                    graph,
                    retract_source,
                    window,
                    None,
                    fluent,
                )
            })
            .and_then(|staged| {
                // Fail closed if staging changed more than the checked assertions.
                if (crate::writer_scope::restricted(graph)
                    && (staged.effective.is_none() || staged.counts.retracted != 0))
                    || (crate::writer_scope::cas::restricted() && staged.effective.is_none())
                {
                    return Err(crate::writer_scope::denied());
                }
                if staged.replayed {
                    return Ok(staged);
                }
                let datums = staged.materialized.as_deref().unwrap_or(datums);
                self.enforce_shacl_poststate(
                    datums,
                    graph,
                    staged.tx_id,
                    fluent.is_some() || !expected.is_empty(),
                )
                .map_err(|e| self.stash_refusal("shacl", e, datums.len()))?;
                if let Some((batch, digest)) = receipt {
                    self.conn.execute(
                        "INSERT INTO owl_batch_receipts(batch,digest,tx) VALUES(?1,?2,?3)",
                        params![batch, digest, staged.tx_id],
                    )?;
                }
                if let Some(ticket) = knot {
                    self.commit_knot_attempt(ticket, staged.tx_id)?;
                }
                crate::promotion_control::claim_commit(source)?;
                Ok(staged)
            });
        observation_guards.finish(staged.is_ok());
        match staged {
            Ok(mut staged) => {
                if staged.replayed {
                    let rollback =
                        crate::store::release::rollback_release(&self.conn, "quipu_transact");
                    self.term_cache.borrow_mut().clear_persistent();
                    self.set_write_in_progress(false);
                    self.clear_pending_write_events();
                    rollback?;
                    return Ok(staged.tx_id);
                }
                let materialized = staged.materialized.take();
                let datums = materialized.as_deref().unwrap_or(datums);
                let tx_id = staged.tx_id;
                let counts = staged.counts;
                // Taken before `staged` moves into after_commit_hooks below.
                let effective = staged.effective.take();
                if let Err(error) = crate::store::release::release(&self.conn, "quipu_transact") {
                    // The commit itself was refused (e.g. by the ownership
                    // fence) and nothing landed: run the same cleanup as the
                    // error path, but record no verdicts or refusal for a
                    // write that passed its gates and was never committed.
                    self.set_write_in_progress(false);
                    if fluent.is_some() {
                        self.term_cache.borrow_mut().clear_persistent();
                    }
                    self.policy_registry = None;
                    self.pending_refusal = None;
                    self.clear_pending_write_events();
                    self.pending_verdicts.clear();
                    self.pending_requests.clear();
                    self.pending_quarantine = None;
                    return Err(error.into());
                }
                let observation_hooks =
                    crate::write_observation::stage(crate::write_observation::Stage::Hooks);
                // A nested release can still be rolled back by its caller.
                if self.conn.is_autocommit() {
                    self.invalidate_policy_registry_if_governance(datums)?;
                } else {
                    self.policy_registry = None;
                }
                self.after_commit_hooks(datums, staged, timestamp, source, graph)?;
                // Bring the resident model up to date: apply the change set when
                // the write vouched for it, drop when it could not (quipu-m9h).
                self.set_write_in_progress(false);
                self.maintain_read_model(graph, effective.as_deref(), tx_id);
                observation_hooks.finish(true);
                // Memory telemetry (memory telemetry): count the commit and sample RSS
                // so a burst-export spike is captured at the write that caused it.
                let kind = crate::write_kind::classify(actor, source);
                crate::metrics::metrics().observe_write(&crate::metrics::writes::WriteCounts {
                    submitted: datums.len() as u64,
                    inferred: counts.inferred as u64,
                    asserted: counts.asserted as u64,
                    retracted: counts.retracted as u64,
                    superseded: counts.superseded as u64,
                    root: graph == crate::schema::ROOT_GRAPH,
                    kind,
                });
                // Count the commit under the requesting client's declared
                // provenance (aegis-7zp4rc). The engine's own writers that a
                // request merely triggers are not that client's writes.
                if !matches!(
                    kind,
                    crate::write_kind::WriteKind::Verdict
                        | crate::write_kind::WriteKind::Reasoner
                        | crate::write_kind::WriteKind::Migration
                ) && let Some(p) = crate::write_provenance::current()
                {
                    crate::metrics::metrics().observe_write_provenance(&p);
                }
                // Q-VERDICT-PERSIST: outside the savepoint, so the accept case
                // and the denial case below record identically.
                self.flush_pending_verdicts(timestamp, actor);
                Ok(tx_id)
            }
            Err(e) => {
                // Undo the staged datums and the transaction row; the store is
                // left byte-identical to before this call (no partial mutation).
                let _ = crate::store::release::rollback_release(&self.conn, "quipu_transact");
                if fluent.is_some() {
                    self.term_cache.borrow_mut().clear_persistent();
                }
                self.policy_registry = None;
                // The suspended model never observed rolled-back rows.
                self.set_write_in_progress(false);
                // Take the staged refusal BEFORE flushing verdicts: the flush
                // runs a nested transact whose own error path would otherwise
                // consume it under the verdict-writer's actor/source.
                let refusal = self.pending_refusal.take();
                // Aborted validation advisories must not ride the audit writer
                // below (or an unrelated later write).
                self.clear_pending_write_events();
                // AFTER the rollback, deliberately. The verdict of a denial is
                // the one worth keeping — an accepted write leaves its own
                // evidence in the facts it wrote, a refused one leaves nothing.
                self.flush_pending_verdicts(timestamp, actor);
                // Same reason, same ordering, for the refusal event
                // recorded only after the rollback succeeded,
                // on the same connection, and never able to mask `e` —
                // `record_refusal` swallows its own failures. Refusals under
                // speculate() are skipped inside (actor/source "speculate").
                if let Some(r) = refusal {
                    self.record_refusal(&r, &self.graph_iri_of(graph), actor, source, timestamp);
                }
                Err(e)
            }
        }
    }
}
