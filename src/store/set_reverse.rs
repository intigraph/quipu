//! Offline retained-state graph-set reverse coordinator.
use super::set_lifecycle_journal::{Journal, Record, Step, refused};
use super::{ReversePlan, ReverseState, Store, graph_multiset_sha256, lock_owner_file};
use crate::graph_catalog::GraphSetCatalog;
use crate::{Result, config::IngestPilotConfig};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

#[path = "set_reverse_catalog.rs"]
mod catalog;

/// Explicit files for an offline reverse. Both writers must be stopped.
pub struct SetReverse<'a> {
    /// Enrolled retained legacy database.
    pub legacy: &'a Path,
    /// Original prepared owner database, held read-only.
    pub owner: &'a Path,
    /// Live catalog, atomically replaced only after every equality proof.
    pub catalog: &'a Path,
    /// Protected bytes of the successor catalog.
    pub next_catalog: &'a [u8],
    /// Existing append-only journal from the forward coordinator.
    pub journal: &'a Path,
    /// Select any member of the complete physical set.
    pub graph: &'a str,
    /// Reconcile and publish; false performs read-only preflight.
    pub execute: bool,
}

/// Reverse a complete set through authenticated enrolled legacy startup.
/// The owner is locked read-only; retirement remains a separate witness step.
pub fn reverse_graph_set(
    config: &IngestPilotConfig,
    req: &SetReverse<'_>,
) -> Result<serde_json::Value> {
    let backend = super::ownership_enroll_pilot::pilot_backend(config)?;
    run(
        req,
        |path, prepared| {
            use crate::ownership_handoff_model::witness::ObjectWitness;
            let witness = super::ownership_enroll::VerifySource {
                profile: &config.profile,
                witness: ObjectWitness::attach(prepared.source.store_id.clone(), &backend),
            };
            Store::open_enrolled_offline(
                path,
                &super::ownership_admission::EnrolledStartup {
                    inventory: &config.inventory,
                    witness: &witness,
                },
            )
        },
        None,
    )
}

fn run(
    req: &SetReverse<'_>,
    open: impl FnOnce(&str, &super::set_prepare::Status) -> Result<Store>,
    crash_after: Option<usize>,
) -> Result<serde_json::Value> {
    let mut steps = 0;
    let mut checkpoint = || {
        steps += 1;
        if crash_after == Some(steps) {
            Err(refused("injected coordinator interruption"))
        } else {
            Ok(())
        }
    };
    let bytes = catalog::read(req.catalog)?;
    GraphSetCatalog::from_json(&bytes)?;
    let next = GraphSetCatalog::from_json(req.next_catalog)?;
    // A journal replay after publication is identified using its original
    // catalog digest; the routed catalog must be retained by the operator.
    let mut journal = Journal::open(req.journal, req.catalog, req.execute)?;
    let owner_path = req
        .owner
        .to_str()
        .ok_or_else(|| refused("owner path is not UTF-8"))?;
    let lock = lock_owner_file(owner_path)?;
    let prepared = lock
        .prepared_set()?
        .ok_or_else(|| refused("missing sealed preparation"))?;
    if prepared.phase != super::set_prepare::Phase::AwaitingAdmission {
        return Err(refused("preparation did not complete"));
    }
    let set_id = prepared.catalog_sha256.clone();
    let graphs: Vec<_> = prepared.members.iter().map(|m| m.graph.as_str()).collect();
    if !graphs.contains(&req.graph) {
        return Err(refused("selected graph is not a member"));
    }
    let original_bytes = lock.prepared_catalog()?;
    let original = GraphSetCatalog::from_json(&original_bytes)?;
    if hex::encode(Sha256::digest(&original_bytes)) != set_id
        || (bytes != original_bytes && bytes != req.next_catalog)
    {
        return Err(refused(
            "catalog differs from sealed routed catalog or successor",
        ));
    }
    catalog::validate(&original, &next, &prepared, req.graph)?;
    let mut cuts = Vec::new();
    for graph in &graphs {
        let rows: Vec<_> = journal
            .records
            .iter()
            .filter(|r| r.set_id == set_id && r.member_graph_iri == *graph)
            .collect();
        let fenced = rows
            .iter()
            .find(|r| r.step == Step::Fenced)
            .ok_or_else(|| refused("member lacks sealed forward fence"))?;
        if rows.iter().filter(|r| r.step == Step::Fenced).count() != 1
            || fenced.owner_file_epoch != prepared.destination.log_epoch
            || !rows.iter().any(|r| r.step == Step::Published)
            || rows.iter().any(|r| {
                r.legacy_current_digest != fenced.legacy_current_digest
                    || r.owner_file_epoch != fenced.owner_file_epoch
            })
        {
            return Err(refused("inconsistent forward member journal"));
        }
        cuts.push(fenced.legacy_current_digest.clone());
    }
    let owner = graphs
        .iter()
        .map(|g| lock.export_routed_graph(g))
        .collect::<Result<Vec<_>>>()?;
    let path = req
        .legacy
        .to_str()
        .ok_or_else(|| refused("legacy path is not UTF-8"))?;
    // Dry run never acquires a writable handle or initializes the legacy file.
    let mut legacy = if req.execute {
        open(path, &prepared)?
    } else {
        Store::open_read_only(path)?
    };
    catalog::legacy_pin(&legacy, &prepared)?;
    if req.execute {
        legacy
            .writer_lease
            .as_ref()
            .ok_or_else(|| refused("missing writer lease"))?
            .claim_exclusive()?;
    }
    let mut apply = |legacy: &mut Store| -> Result<serde_json::Value> {
        let mut receipts = Vec::new();
        // Validate every member before the first mutation, including on resume.
        for ((graph, facts), cut) in graphs.iter().zip(&owner).zip(&cuts) {
            legacy.reverse_state_retained(
                &ReversePlan {
                    graph,
                    catalog_revision: prepared.catalog_revision,
                    generation: prepared.route_generation,
                },
                facts,
                Some(cut),
            )?;
        }
        for ((graph, facts), cut) in graphs.iter().zip(&owner).zip(&cuts) {
            let plan = ReversePlan {
                graph,
                catalog_revision: prepared.catalog_revision,
                generation: prepared.route_generation,
            };
            let at = crate::time::now_iso();
            let mut state = legacy.reverse_state_retained(&plan, facts, Some(cut))?.0;
            if req.execute {
                if !journal.records.iter().any(|r| {
                    r.set_id == set_id
                        && r.member_graph_iri == *graph
                        && r.step == Step::Reconciling
                }) {
                    journal.append(Record {
                        set_id: set_id.clone(),
                        member_graph_iri: (*graph).into(),
                        step: Step::Reconciling,
                        legacy_current_digest: cut.clone(),
                        owner_file_epoch: prepared.destination.log_epoch.clone(),
                        tx_id: legacy.latest_tx_id()?,
                        ts: at.clone(),
                    })?;
                    checkpoint()?;
                }
                while state != ReverseState::Lifted {
                    state = legacy.reverse_step_retained(&plan, facts, &at, Some(cut))?;
                    checkpoint()?;
                }
                if !journal.records.iter().any(|r| {
                    r.set_id == set_id && r.member_graph_iri == *graph && r.step == Step::Reversed
                }) {
                    journal.append(Record {
                        set_id: set_id.clone(),
                        member_graph_iri: (*graph).into(),
                        step: Step::Reversed,
                        legacy_current_digest: cut.clone(),
                        owner_file_epoch: prepared.destination.log_epoch.clone(),
                        tx_id: legacy.latest_tx_id()?,
                        ts: at.clone(),
                    })?;
                    checkpoint()?;
                }
            }
            receipts.push(serde_json::json!({"graph":graph,"state":state.as_str(),
            "owner_digest":graph_multiset_sha256(graph,facts)}));
        }
        if req.execute {
            for (graph, facts) in graphs.iter().zip(&owner) {
                if graph_multiset_sha256(graph, &legacy.export_routed_graph(graph)?)
                    != graph_multiset_sha256(graph, facts)
                {
                    return Err(refused("member equality lost before publication"));
                }
            }
            if bytes != req.next_catalog {
                catalog::publish(req.catalog, &bytes, req.next_catalog)?;
                checkpoint()?;
            }
        }
        Ok(
            serde_json::json!({"members":receipts,"catalog_published":req.execute,
        "next_barrier":"separate set-aware witnessed retirement","file_epoch_unchanged":true}),
        )
    };
    if req.execute {
        legacy.ownership_operation(apply)
    } else {
        apply(&mut legacy)
    }
}

#[cfg(test)]
#[path = "set_reverse_tests.rs"]
mod tests;
