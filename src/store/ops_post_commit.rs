//! Effects that run after the transaction commit boundary.

use super::{Datum, Staged, Store};
use crate::{embedding, error::Result};

impl Store {
    /// Mapping settlement emits per-graph fact counts only after its outer
    /// commit. Request provenance is counted once by the logical-tx caller.
    pub(in crate::store) fn observe_mapping_batch(
        submitted: usize,
        staged: &Staged,
        actor: &str,
        graph: i64,
    ) {
        let counts = staged.counts;
        let kind =
            crate::write_kind::classify(Some(actor), Some(crate::store::mapping_atomic::SOURCE));
        crate::metrics::metrics().observe_write(&crate::metrics::writes::WriteCounts {
            submitted: submitted as u64,
            inferred: counts.inferred as u64,
            asserted: counts.asserted as u64,
            retracted: counts.retracted as u64,
            superseded: counts.superseded as u64,
            root: graph == crate::schema::ROOT_GRAPH,
            kind,
        });
    }

    /// Post-commit side effects: auto-embedding and reactive observers. Runs
    /// after the savepoint is released (the write is durable relative to the
    /// parent), preserving the previous ordering.
    pub(in crate::store) fn after_commit_hooks(
        &mut self,
        datums: &[Datum],
        staged: Staged,
        timestamp: &str,
        source: Option<&str>,
        _graph: i64,
    ) -> Result<()> {
        let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::IndexMaintenance);
        // Domain/range inference adds type facts about nodes the caller did not
        // name, such as the target of an edge. The fact triggers have already
        // dropped those nodes' keyword documents, and vector work queued for
        // them by an earlier write is now stale. Rebuild both here: no other
        // write owns them, so skipping them leaves a node searchable by its
        // bare label only.
        let mut entity_ids = embedding::touched_entity_ids(datums);
        entity_ids.extend(&staged.inferred_entities);
        entity_ids.sort_unstable();
        entity_ids.dedup();
        if self.entity_lexical_ready()? {
            self.refresh_entities_lexical_in_graph(&entity_ids, _graph)?;
        }
        // Post-transact hook: auto-embed touched entities.
        // Skipped when a vector search delegate is set — embeddings belong in
        // the external index layer (e.g. Bobbin's LanceDB).
        if self.embedding_config.auto_embed
            && self.vector_delegate.is_none()
            && let Some(provider) = &self.embedding_provider
        {
            if self.defer_auto_embed {
                // Deferred path: do only the cheap parts here —
                // close retired embeddings and build texts — and queue the
                // multi-second ONNX embed for the caller to run OUTSIDE the
                // store lock. An episode write's lock hold-time drops from
                // ~seconds (embed under lock) to the transact itself.
                let work = embedding::collect_embed_work(self, &entity_ids, timestamp, datums)?;
                if !work.is_empty() {
                    match &mut self.pending_embed {
                        Some(pending) => pending.merge(work),
                        None => self.pending_embed = Some(work),
                    }
                }
            } else {
                embedding::auto_embed_entities(
                    self,
                    provider,
                    &entity_ids,
                    timestamp,
                    self.embedding_config.embed_batch_size,
                    datums,
                )?;
            }
        }

        // Notify registered observers. Observers may call store.transact()
        // directly for per-rule provenance. Cloning the Arc vec first
        // avoids a borrow conflict with &mut self.
        #[cfg(feature = "reactive-reasoner")]
        {
            use crate::store::Delta;
            use crate::write_observation::observers as cost;

            if !self.observers.is_empty() {
                let delta = Delta {
                    graph: _graph,
                    tx: staged.tx_id,
                    asserts: staged.asserts,
                    retracts: staged.retracts,
                    source: source.map(String::from),
                };

                let observers: Vec<_> = self.observers.clone();
                // Request shapes judge the caller's datums, which are already
                // committed here; derivations stay under the store's own
                // validation policy (aegis-2i6). Inheriting them refused
                // derived writes about unrelated nodes and answered 400 for a
                // write that had landed.
                let request_shapes = self.write_shapes.take();
                let write = cost::write();
                let notified = observers
                    .iter()
                    .try_for_each(|obs| cost::run(obs.name(), || obs.after_commit(self, &delta)));
                drop(write);
                self.write_shapes = request_shapes;
                notified?;
            }
        }

        // `staged` (its tx id / written indices) and `source` are only consumed
        // by the reactive-reasoner observer dispatch above.
        #[cfg(not(feature = "reactive-reasoner"))]
        let _ = (staged, source);

        Ok(())
    }
}

#[cfg(all(test, feature = "owl"))]
#[path = "ops_post_commit_tests.rs"]
mod tests;
