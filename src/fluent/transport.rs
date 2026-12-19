//! Wire values for the admitted fluent adapter, over the native writer only.
use super::{Current, Policy, Scalar, invalid, native_registry, writer};
use crate::{Result, Store};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// An append contains domain data, never caller-selected writer/tx/recording time.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppendRequest {
    pub graph: String,
    pub fluent: String,
    pub event: String,
    pub subject: String,
    pub predicate: String,
    pub property_shape: String,
    pub as_of: String,
    pub value: Scalar,
}

/// A derived value and its immutable producing transactions, at a store snapshot.
#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub graph: String,
    pub fluent: String,
    pub policy: Policy,
    pub current: Current,
    pub producing_txs: BTreeSet<u64>,
    pub snapshot_tx: i64,
}

/// A fluent's projected value: the current values, or `None` before the
/// projection has any input.
pub type Projection = Option<BTreeSet<Scalar>>;

/// The transactions after a cursor at which a fluent's projected value
/// changed, each with the value it changed to.
#[derive(Debug, PartialEq, Eq)]
pub struct ProjectedChanges {
    /// `(tx, value)` in transaction order; never two equal values in a row,
    /// and the first differs from the value at the cursor.
    pub changes: Vec<(i64, Projection)>,
    /// Every transaction up to here has been examined; resume the walk after it.
    pub scanned: i64,
    /// Whether the walk reached the snapshot head, rather than its budget.
    pub complete: bool,
}

fn graph_id(store: &Store, graph: &str) -> Result<i64> {
    writer::iri(graph)?;
    let id = if graph == crate::schema::ROOT_GRAPH_IRI {
        0
    } else {
        store
            .lookup(graph)?
            .ok_or_else(|| invalid("unknown graph"))?
    };
    if store.graph_class(id)?.is_none() {
        return Err(invalid("unknown graph"));
    }
    Ok(id)
}

impl Store {
    /// Append through native reservation, ownership, SHACL and immutable-log checks.
    /// The caller must already have scoped verified transaction identity.
    pub fn append_fluent_observation(&mut self, request: &AppendRequest) -> Result<i64> {
        let graph = graph_id(self, &request.graph)?;
        self.append_fluent_native(
            &writer::Append {
                fluent: request.fluent.clone(),
                event: request.event.clone(),
                subject: request.subject.clone(),
                predicate: request.predicate.clone(),
                property_shape: request.property_shape.clone(),
                as_of: request.as_of.clone(),
                value: request.value.clone(),
            },
            graph,
        )
    }

    /// Read the existing native graph; an absent declaration is an error, not zero.
    pub fn fluent_snapshot(&self, graph: &str, fluent: &str) -> Result<Snapshot> {
        let id = graph_id(self, graph)?;
        writer::iri(fluent)?;
        let (registry, log) = native_registry::load(self, id)?;
        let policy = registry.policy(fluent)?;
        let current = registry.current(fluent, &log)?;
        let producing_txs = log
            .events
            .values()
            .filter(|event| current.produced_by.contains(&event.order.event))
            .map(|event| event.order.tx)
            .collect();
        Ok(Snapshot {
            graph: graph.into(),
            fluent: fluent.into(),
            policy,
            current,
            producing_txs,
            snapshot_tx: self.latest_tx_id()?,
        })
    }

    /// The fluent's projected value changes after transaction `after`,
    /// examining at most `budget` of the graph's later observation
    /// transactions. Observations are append-only, so the value after a
    /// transaction is the projection of the events committed through it; an
    /// append that leaves the projection unchanged yields no change. A prefix
    /// with no derivable value (no input yet, or a fluent not yet declared)
    /// projects to `None`. An unknown graph refuses.
    pub fn fluent_changes(
        &self,
        graph: &str,
        fluent: &str,
        after: i64,
        budget: usize,
    ) -> Result<ProjectedChanges> {
        let id = graph_id(self, graph)?;
        writer::iri(fluent)?;
        let head = self.latest_tx_id()?;
        // A fluent is declared by its first observation; before that it has
        // no value and no candidate transaction.
        let (registry, log) = native_registry::load(self, id)?;
        let at = |tx: u64| -> Projection {
            registry
                .current(fluent, &log.through(tx))
                .ok()
                .map(|current| current.values)
        };
        let after = u64::try_from(after).map_err(|_| invalid("negative cursor"))?;
        let mut last = at(after);
        let mut changes = Vec::new();
        let candidates = log.txs_after(after);
        let complete = candidates.len() <= budget;
        let mut scanned = after;
        for tx in candidates.into_iter().take(budget) {
            scanned = tx;
            let value = at(tx);
            if value != last {
                let tx = i64::try_from(tx).map_err(|_| invalid("transaction out of range"))?;
                changes.push((tx, value.clone()));
                last = value;
            }
        }
        let scanned = if complete {
            head
        } else {
            i64::try_from(scanned).map_err(|_| invalid("transaction out of range"))?
        };
        Ok(ProjectedChanges {
            changes,
            scanned,
            complete,
        })
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
