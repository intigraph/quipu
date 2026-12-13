//! Multi-graph batch writes: one SPARQL Update touching several graphs commits
//! all-or-nothing, one transaction per graph (aegis-xajsgn).

use crate::error::Result;

use super::{Datum, Store};

impl Store {
    /// Ordinary graph writes sharing one transaction and commit boundary.
    /// Unlike `transact_graph_batches_tx`, no graph gets a separate tx id.
    pub(crate) fn transact_graphs_atomic(
        &mut self,
        batches: &[(i64, Vec<Datum>)],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
    ) -> Result<i64> {
        self.ensure_ownership_writable()?;
        if batches.is_empty() || !self.conn.is_autocommit() || self.write_in_progress() {
            return Err(crate::Error::InvalidValue(
                "multi-graph write requires parts and an independent transaction".into(),
            ));
        }
        // The fact-log claim key excludes g. Never silently coalesce claims
        // from different graphs under the shared transaction id.
        let mut claims = std::collections::BTreeMap::new();
        let mut graphs = std::collections::BTreeSet::new();
        for (graph, datums) in batches {
            if !graphs.insert(*graph) {
                return Err(crate::Error::InvalidValue("duplicate graph part".into()));
            }
            self.assert_write_target_allowed(*graph, source)?;
            if let Err(error) = self.enforce_graph_authority_for(*graph, datums) {
                let refusal =
                    super::events::PendingRefusal::from_error("authority", &error, datums.len());
                self.record_refusal(
                    &refusal,
                    &self.graph_iri_of(*graph),
                    actor,
                    source,
                    timestamp,
                );
                return Err(error);
            }
            for d in datums {
                let key = (d.entity, d.attribute, d.value.to_bytes());
                if claims.insert(key, *graph).is_some_and(|g| g != *graph) {
                    return Err(crate::Error::InvalidValue(
                        "multi-graph parts alias a claim across graphs".into(),
                    ));
                }
            }
        }
        self.conn.execute_batch("SAVEPOINT quipu_atomic_graphs")?;
        self.set_write_in_progress(true);
        let mut failed_graph = batches[0].0;
        let result = (|| {
            let tx = crate::transaction_auth::begin(&self.conn, timestamp, actor, source)?;
            let mut staged = Vec::new();
            for (graph, datums) in batches {
                failed_graph = *graph;
                let stage = self.stage_and_guard_window(
                    datums,
                    timestamp,
                    actor,
                    source,
                    *graph,
                    None,
                    None,
                    Some(super::ops::SharedTransaction::AtomicGraphs(tx)),
                    None,
                )?;
                staged.push((*graph, datums, stage));
            }
            for (graph, datums, _) in &staged {
                failed_graph = *graph;
                self.enforce_shacl_poststate(datums, *graph, tx, true)
                    .map_err(|e| self.stash_refusal("shacl", e, datums.len()))?;
            }
            crate::promotion_control::claim_commit(source)?;
            Ok((tx, staged))
        })();
        let committed = match result {
            Ok(staged) => crate::store::release::release(&self.conn, "quipu_atomic_graphs")
                .map(|()| staged)
                .map_err(crate::Error::from),
            Err(error) => {
                let _ = crate::store::release::rollback_release(&self.conn, "quipu_atomic_graphs");
                Err(error)
            }
        };
        self.set_write_in_progress(false);
        self.invalidate_read_model();
        let (tx, staged) = match committed {
            Ok(staged) => staged,
            Err(error) => {
                self.term_cache.borrow_mut().clear_persistent();
                // Match ordinary admission: preserve the refusal before the
                // nested audit writer can consume it, then persist denial
                // evidence only after the application savepoint rolled back.
                let refusal = self.pending_refusal.take();
                self.clear_pending_write_events();
                self.flush_pending_verdicts(timestamp, actor);
                if let Some(refusal) = refusal {
                    self.record_refusal(
                        &refusal,
                        &self.graph_iri_of(failed_graph),
                        actor,
                        source,
                        timestamp,
                    );
                }
                return Err(error);
            }
        };
        let mut hook_error = None;
        for (graph, datums, stage) in staged {
            if let Err(error) = self.after_commit_hooks(datums, stage, timestamp, source, graph) {
                hook_error.get_or_insert(error);
            }
            if let Err(error) = self.invalidate_policy_registry_if_governance(datums) {
                hook_error.get_or_insert(error);
            }
        }
        self.flush_pending_verdicts(timestamp, actor);
        match hook_error {
            Some(error) => Err(error),
            None => Ok(tx),
        }
    }

    /// Atomically apply already-planned changes to multiple RDF graphs.
    ///
    /// Each graph still passes through the normal authority, SHACL, OWL, and
    /// governed-policy gates. The outer savepoint makes a multi-operation
    /// SPARQL Update all-or-nothing across those graph-scoped transactions.
    pub fn transact_graph_batches(
        &mut self,
        batches: &[(i64, Vec<Datum>)],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
    ) -> Result<()> {
        self.transact_graph_batches_tx(batches, timestamp, actor, source)
            .map(|_| ())
    }

    /// [`Self::transact_graph_batches`], returning each graph's transaction
    /// id as `(graph, tx)` in batch order, so a caller can report what it
    /// committed (aegis-xajsgn).
    pub fn transact_graph_batches_tx(
        &mut self,
        batches: &[(i64, Vec<Datum>)],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
    ) -> Result<Vec<(i64, i64)>> {
        self.ensure_ownership_writable()?;
        self.conn.execute_batch("SAVEPOINT quipu_multi_graph")?;
        let mut txs = Vec::with_capacity(batches.len());
        for (graph, datums) in batches {
            match self.transact_to_graph(datums, timestamp, actor, source, *graph) {
                Ok(tx) => txs.push((*graph, tx)),
                Err(error) => {
                    crate::store::release::rollback_release(&self.conn, "quipu_multi_graph")?;
                    self.read_model.borrow_mut().clear();
                    return Err(error);
                }
            }
        }
        // A routed /update's commit witness rides this same savepoint, so the
        // data and the witness commit or roll back together (aegis-n0wc.5 H3).
        #[cfg(unix)]
        if let Some(&(_, tx)) = txs.last()
            && let Some(ticket) = crate::store::knot_completion::update::take_pending()
        {
            let witnessed = self.commit_update_attempt(&ticket, tx);
            if let Err(error) = witnessed {
                crate::store::release::rollback_release(&self.conn, "quipu_multi_graph")?;
                self.read_model.borrow_mut().clear();
                return Err(error);
            }
        }
        crate::store::release::release(&self.conn, "quipu_multi_graph")?;
        Ok(txs)
    }
}
