//! Offline set cutover. Only a complete, sealed, admitted and fenced set can publish.
use super::{GraphFact, Store};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[path = "set_cutover_catchup.rs"]
mod catchup;
#[path = "set_coordinator.rs"]
mod coordinator;
#[path = "set_cutover_io.rs"]
mod io;
#[path = "set_move.rs"]
mod set_move;
use super::set_lifecycle::{digest, journal, proof::Proven, proof::Watch};
pub use coordinator::{coordinator_status, retire_reversed_set};
pub(crate) use io::open_legacy;
pub(super) use io::routed_witness;
pub use io::{CutoverFile, cutover_pilot_set};
use journal::Journal;
use journal::Step;
pub use set_move::{Move, Moved, move_pilot_set};

#[cfg(test)]
#[path = "set_cutover_tests.rs"]
mod tests;

fn refused(why: impl std::fmt::Display) -> Error {
    Error::PolicyDenied(format!("graph-set cutover: {why}"))
}

/// An exact offline operation packet. The catalog is the sealed planning
/// catalog; publication creates a new immutable file, never replaces a route.
pub struct Cutover<'a> {
    pub catalog: &'a [u8],
    pub journal: &'a Path,
    pub publish_catalog: &'a Path,
    pub execute: bool,
}

/// Durable progress, independent of which process performed a member crossing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutoverStatus {
    pub set_id: String,
    pub catalog_revision: u64,
    pub generation: u64,
    pub published: bool,
    pub members: Vec<MemberStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberStatus {
    pub graph: String,
    pub step: String,
    pub legacy_current_digest: String,
    pub owner_restart_tx: i64,
}

/// Shared lifecycle digest: sorted N-Quads with lossless validity and source
/// annotations. The typed byte annotation preserves native literal identity.
pub(crate) fn current_digest(store: &Store, graph: &str) -> Result<String> {
    digest::declared_member_digest(store, graph)
}

/// What this process already read while it kept both exclusive leases.
struct Evidence {
    /// Owner counters from before the sealed plan was decoded.
    plan: Watch,
    seal: super::set_prepare::Status,
    legacy: Proven,
    /// Read inside the crossing, after the last catch-up write.
    owner: Option<Proven>,
}

fn run(
    legacy: &mut Store,
    owner: &mut Store,
    request: &Cutover<'_>,
    edge: impl FnMut(&str) -> Result<()>,
) -> Result<CutoverStatus> {
    run_with(legacy, owner, request, None, edge)
}

/// The digest of one legacy member as the file is now. Without evidence from
/// this process that is always a full read.
fn legacy_digest(
    evidence: &mut Option<&mut Evidence>,
    legacy: &Store,
    graph: &str,
) -> Result<Option<String>> {
    match evidence {
        Some(e) => Ok(e.legacy.current(legacy)?.get(graph).cloned()),
        None => current_digest(legacy, graph).map(Some),
    }
}

/// As [`legacy_digest`], for the owner after its crossing.
fn owner_digest(
    evidence: &mut Option<&mut Evidence>,
    owner: &Store,
    graph: &str,
) -> Result<Option<String>> {
    match evidence.as_deref_mut() {
        Some(e) => match &mut e.owner {
            Some(read) => Ok(read.current(owner)?.get(graph).cloned()),
            None => Err(refused("owner members were not read after the crossing")),
        },
        None => current_digest(owner, graph).map(Some),
    }
}

fn run_with(
    legacy: &mut Store,
    owner: &mut Store,
    request: &Cutover<'_>,
    mut evidence: Option<&mut Evidence>,
    mut edge: impl FnMut(&str) -> Result<()>,
) -> Result<CutoverStatus> {
    io::same_directory(request.journal, request.publish_catalog)?;
    let seal = match evidence.as_deref() {
        Some(e) if e.plan.holds(owner)? => e.seal.clone(),
        _ => owner
            .read_prepare()?
            .ok_or_else(|| refused("missing preparation evidence"))?
            .status()
            .clone(),
    };
    let seal = &seal;
    if seal.phase != super::set_prepare::Phase::AwaitingAdmission
        || seal.catalog_sha256 != io::digest(request.catalog)
        || seal.source.store_id != legacy.store_id()?
        || seal.source.log_epoch != legacy.log_epoch()?
        || !io::same_pin(legacy, &seal.source)?
        || seal.destination.store_id != owner.store_id()?
        || seal.destination.log_epoch != owner.log_epoch()?
        || !io::same_pin(owner, &seal.destination)?
    {
        return Err(refused(
            "catalog or legacy file does not match the sealed preparation",
        ));
    }
    let set_id = seal.destination.store_id.clone();
    let binding = journal::Binding {
        version: 1,
        set_id: set_id.clone(),
        catalog_sha256: seal.catalog_sha256.clone(),
        preparation_sha256: io::digest(&serde_json::to_vec(seal).map_err(refused)?),
    };
    let mut journal = Journal::existing(request.journal, &binding, request.execute)?;
    let generation = i64::try_from(seal.route_generation).map_err(refused)?;
    let catalog = crate::graph_catalog::GraphSetCatalog::from_json(request.catalog)?;
    if catalog.physical().revision() != seal.catalog_revision {
        return Err(refused("catalog revision differs from preparation"));
    }
    let graphs: Vec<_> = seal.members.iter().map(|m| m.graph.as_str()).collect();
    if journal
        .records
        .iter()
        .any(|r| r.set_id == set_id && !graphs.contains(&r.member_graph_iri.as_str()))
    {
        return Err(refused(
            "coordinator contains a member outside the sealed set",
        ));
    }
    legacy.verify_routed_fence()?;
    let fences = legacy.routed_graph_fence_rows()?;
    // Validate EVERY prerequisite before forwarding even the first member.
    for graph in &graphs {
        let record = journal
            .last(&set_id, graph)
            .ok_or_else(|| refused("missing member admission/fence"))?;
        if !matches!(
            record.step,
            Step::Fenced | Step::Forwarded | Step::Published
        ) || record.owner_file_epoch != seal.destination.log_epoch
            || !fences.iter().any(|(g, r, n)| {
                g == graph && (*r, *n) == (seal.catalog_revision, seal.route_generation)
            })
            || legacy_digest(&mut evidence, legacy, graph)? != record.legacy_current_digest
        {
            return Err(refused(
                "member is not admitted and fenced at the sealed cut",
            ));
        }
    }
    let published = io::publication(request.publish_catalog, request.catalog)?;
    if published
        && graphs.iter().any(|g| {
            journal
                .last(&set_id, g)
                .is_none_or(|r| r.step == Step::Fenced)
        })
    {
        return Err(refused(
            "catalog exists without whole-set forwarding evidence",
        ));
    }
    for graph in &graphs {
        let record = journal.last(&set_id, graph).unwrap();
        if record.step != Step::Fenced {
            io::verify_boundary(owner, graph, generation, record.tx_id)?;
            io::require_source_boundary(legacy, graph, generation)?;
        }
    }
    if request.execute {
        io::sync_parent(request.journal)?;
        if let Some(e) = evidence.as_deref_mut().filter(|_| !published) {
            let sealed: Vec<_> = graphs
                .iter()
                .filter_map(|graph| journal.last(&set_id, graph).cloned())
                .collect();
            let since = seal.source_transaction;
            e.owner = Some(io::cross_set(owner, legacy, generation, &sealed, since)?);
            edge("owner-commit")?;
        }
        for graph in &graphs {
            let mut record = journal.last(&set_id, graph).unwrap().clone();
            if record.step == Step::Fenced {
                let boundary = if let Some(e) = evidence.as_deref_mut() {
                    let boundary = io::crossed(owner, graph, generation)?;
                    // The boundary row and its transaction marker.
                    e.legacy.watch.allow(legacy, 2, |s| {
                        io::source_boundary(s, graph, generation, &record.ts)
                    })?;
                    boundary
                } else {
                    let since = seal.source_transaction;
                    let boundary =
                        io::forward_member(owner, legacy, graph, generation, &record, since)?;
                    edge("owner-commit")?;
                    io::source_boundary(legacy, graph, generation, &record.ts)?;
                    boundary
                };
                edge("legacy-commit")?;
                record.step = Step::Forwarded;
                record.tx_id = boundary;
                journal.append(record)?;
                edge("forwarded-record")?;
            }
        }
        if !published {
            // No partial set can reach publication, including on resume.
            if evidence.is_some()
                && !(io::same_pin(legacy, &seal.source)? && io::same_pin(owner, &seal.destination)?)
            {
                return Err(refused("a database file was replaced during the stop"));
            }
            for graph in &graphs {
                let record = journal.last(&set_id, graph).unwrap();
                if record.step != Step::Forwarded
                    || owner_digest(&mut evidence, owner, graph)? != record.legacy_current_digest
                    || (evidence.is_some()
                        && legacy_digest(&mut evidence, legacy, graph)?
                            != record.legacy_current_digest)
                {
                    return Err(refused("whole-set forwarding equality is unproven"));
                }
                io::verify_boundary(owner, graph, generation, record.tx_id)?;
                io::source_boundary(legacy, graph, generation, &record.ts)?;
            }
            io::publish(request.publish_catalog, request.catalog)?;
            edge("catalog-published")?;
        }
        io::sync_parent(request.publish_catalog)?;
        for graph in &graphs {
            let mut record = journal.last(&set_id, graph).unwrap().clone();
            if record.step == Step::Forwarded {
                record.step = Step::Published;
                journal.append(record)?;
                edge("published-record")?;
            }
        }
    }
    Ok(CutoverStatus {
        set_id: set_id.clone(),
        catalog_revision: seal.catalog_revision,
        generation: seal.route_generation,
        published: io::publication(request.publish_catalog, request.catalog)?,
        members: graphs
            .iter()
            .map(|g| {
                let r = journal.last(&set_id, g).unwrap();
                MemberStatus {
                    graph: (*g).into(),
                    step: format!("{:?}", r.step),
                    legacy_current_digest: r.legacy_current_digest.clone().unwrap(),
                    owner_restart_tx: r.tx_id,
                }
            })
            .collect(),
    })
}
