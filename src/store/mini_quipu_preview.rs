//! Read-only, owner-bound planning with transient terms, never the home writer.
use std::{collections::BTreeSet, path::Path};

use serde::Serialize;

use super::{MergeRequest, MiniForkEntry, admit, later_base, plan, x4};
use crate::{Result, Store, graph_catalog::GraphSetCatalog};

/// A held slot qualified by its writable member graph.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewConflict {
    /// Absolute member graph IRI.
    pub graph: String,
    /// The shared fork planner's conflict, with RDF terms instead of IDs.
    #[serde(flatten)]
    pub record: crate::merge3::DecisionRecord,
}

/// A plan bound to the frozen incoming, home snapshot, base, mode and timestamp.
/// It does not promise that a later write passes the current write/shape gates.
#[derive(Debug, Clone, Serialize)]
pub struct MergePreview {
    /// Portable decision files must name this exact digest.
    pub plan_digest: String,
    /// Identity-qualified frozen incoming head.
    pub incoming: String,
    /// Selected partial/atomic mode.
    pub mode: String,
    /// Graph-qualified conflicts, including those held in partial modes.
    pub conflicts: Vec<PreviewConflict>,
    /// Number of datums in the receive step.
    pub receive_count: usize,
    /// Number of datums in the decide step.
    pub decide_count: usize,
    /// Slots held by partial selection (zero for atomic).
    pub held: usize,
    /// Incoming dictionary terms absent at home; no numeric transient IDs escape.
    pub new_terms: BTreeSet<String>,
}

pub(super) fn build(
    home: &Store,
    mini: &Store,
    entry: &MiniForkEntry,
    req: &MergeRequest<'_>,
) -> Result<MergePreview> {
    let incoming = format!(
        "{}@{}#{}",
        entry.store_id,
        entry.log_epoch,
        mini.latest_tx_id()?
    );
    let (base, _) = later_base(mini, entry, &incoming)?;
    let binding = serde_json::to_vec(&(
        "quipu-mini-plan/v1",
        entry,
        &incoming,
        &base,
        home.latest_tx_id()?,
        home.get_combined_shapes()?,
        super::super::live_digest_with_budget(
            mini,
            mini.latest_tx_id()?,
            &entry.writable,
            entry.base_row_budget,
        )?,
        req.mode.code(),
        req.timestamp,
    ))
    .map_err(|e| crate::Error::Serialization(e.to_string()))?;
    let mut out = MergePreview {
        plan_digest: crate::share::sha256(&binding),
        incoming,
        mode: req.mode.code().into(),
        conflicts: Vec::new(),
        receive_count: 0,
        decide_count: 0,
        held: 0,
        new_terms: BTreeSet::new(),
    };
    for graph in &entry.writable {
        let (_, mg, p) = plan::plan_member_with(
            home,
            mini,
            graph,
            (&base, entry.base.local_tx),
            None,
            req.mode.into(),
            Some(req.timestamp),
            true,
        )?;
        out.receive_count += p.receive.len();
        out.decide_count += p.decide.len();
        out.held += p.held;
        out.conflicts
            .extend(p.conflicts.into_iter().map(|record| PreviewConflict {
                graph: graph.clone(),
                record,
            }));
        for fact in mini.current_facts_in_graph(mg)? {
            let mut ids = vec![fact.entity, fact.attribute];
            if let crate::types::Value::Ref(id) = fact.value {
                ids.push(id);
            }
            for id in ids {
                let iri = mini.resolve(id)?;
                if home.lookup(&iri)?.is_none() {
                    out.new_terms.insert(iri);
                }
            }
        }
    }
    // Atomic holds the entire multi-member operation when any member conflicts.
    if req.mode == super::MergeMode::Atomic && !out.conflicts.is_empty() {
        out.receive_count = 0;
        out.decide_count = 0;
    }
    out.conflicts.sort_by(|a, b| {
        (&a.graph, &a.record.subject, &a.record.predicate).cmp(&(
            &b.graph,
            &b.record.subject,
            &b.record.predicate,
        ))
    });
    Ok(out)
}

pub(super) fn preview(
    catalog: &GraphSetCatalog,
    home: &Store,
    path: &Path,
    req: &MergeRequest<'_>,
    cold: bool,
) -> Result<MergePreview> {
    home.require_ownership()?;
    if req.decided.is_some() {
        return Err(super::decisions::invalid(
            "preview expects an undecided request",
        ));
    }
    let _snapshot = if home.conn.is_autocommit() {
        Some(home.conn.unchecked_transaction()?)
    } else {
        None
    };
    let entry = super::super::mini_fork_entry(home, req.name)?.ok_or_else(|| {
        super::refused(
            super::MergeRefusal::RegistryClosed,
            "no such registry entry",
        )
    })?;
    let mini = admit(home, path, &entry, cold)?;
    let _mini_snapshot = if mini.conn.is_autocommit() {
        Some(mini.conn.unchecked_transaction()?)
    } else {
        None
    };
    home.ensure_ownership_writable()?;
    x4(catalog, &entry)?;
    build(home, &mini, &entry, req)
}

/// Preview a cold mini whose members belong to the legacy owner. Requires the
/// same frozen local file as cold merge; opens home only for a read snapshot.
pub fn preview_cold_on_legacy(
    catalog: &GraphSetCatalog,
    home: &Store,
    path: &Path,
    req: &MergeRequest<'_>,
) -> Result<MergePreview> {
    let groups = catalog.plan_read(&[crate::schema::ROOT_GRAPH_IRI])?;
    if groups.len() != 1 || groups[0].owner.store_id != home.store_id()? {
        return Err(super::decisions::invalid(
            "preview is not on the legacy owner",
        ));
    }
    preview(catalog, home, path, req, true)
}

impl super::GraphSetOwner {
    /// Plan on a dedicated read-only connection; never acquire the writer.
    pub fn preview_mini_quipu_cold(
        &self,
        path: &Path,
        req: &MergeRequest<'_>,
    ) -> Result<MergePreview> {
        self.owner
            .read(|home| preview(&self.catalog, home, path, req, true))
    }
}
