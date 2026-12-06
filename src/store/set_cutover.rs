//! Offline set cutover. Only a complete, sealed, admitted and fenced set can publish.
use super::{GraphFact, Store, graph_multiset_sha256};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[path = "set_cutover_io.rs"]
mod io;
#[path = "set_cutover_journal.rs"]
pub(crate) mod journal;
pub use io::{CutoverFile, cutover_pilot_set};
use journal::{Journal, Step};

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
    facts_digest(store, graph, &store.export_routed_graph(graph)?)
}

fn facts_digest(store: &Store, graph: &str, facts: &[GraphFact]) -> Result<String> {
    use oxrdf::{BlankNode, NamedNode, NamedOrBlankNode, Term};
    let node = |iri: &str| -> Result<NamedOrBlankNode> {
        if let Some(label) = iri.strip_prefix("_:") {
            Ok(BlankNode::new(label).map_err(refused)?.into())
        } else {
            Ok(NamedNode::new(iri).map_err(refused)?.into())
        }
    };
    let mut lines = Vec::new();
    for f in facts {
        let (object, bytes) = match &f.fact.object {
            Ok(iri) => (Term::from(node(iri)?), String::new()),
            Err(v) => (
                crate::rdf::value_to_term(store, v)?,
                hex::encode(v.to_bytes()),
            ),
        };
        lines.push(format!(
            "{} {} {} {} . # {}\n",
            node(&f.fact.subject)?,
            NamedNode::new(&f.fact.predicate).map_err(refused)?,
            object,
            NamedNode::new(graph).map_err(refused)?,
            serde_json::to_string(&(&f.fact.valid_from, &f.source, bytes)).map_err(refused)?
        ));
    }
    lines.sort();
    Ok(io::digest(lines.concat().as_bytes()))
}

fn run(
    legacy: &mut Store,
    owner: &mut Store,
    request: &Cutover<'_>,
    mut edge: impl FnMut(&str) -> Result<()>,
) -> Result<CutoverStatus> {
    let token = if request.execute {
        Some(super::ownership_latch::exclusive(request.journal)?)
    } else {
        None
    };
    io::same_directory(request.journal, request.publish_catalog)?;
    let mut journal = Journal::read(request.journal)?;
    let seal = owner
        .read_prepare()?
        .ok_or_else(|| refused("missing preparation evidence"))?;
    let seal = seal.status();
    if seal.phase != super::set_prepare::Phase::AwaitingAdmission
        || seal.catalog_sha256 != io::digest(request.catalog)
        || seal.source.store_id != legacy.store_id()?
        || seal.source.log_epoch != legacy.log_epoch()?
        || !io::same_pin(legacy, &seal.source)?
    {
        return Err(refused(
            "catalog or legacy file does not match the sealed preparation",
        ));
    }
    let set_id = format!("{}:{}", seal.catalog_sha256, seal.destination.store_id);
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
            || current_digest(legacy, graph)? != record.legacy_current_digest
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
        let token = token.as_ref().unwrap();
        io::sync_parent(request.journal)?;
        for graph in &graphs {
            let mut record = journal.last(&set_id, graph).unwrap().clone();
            if record.step == Step::Fenced {
                let facts = legacy.export_routed_graph(graph)?;
                let boundary = io::forward_member(owner, graph, generation, &record.ts, &facts)?;
                edge("owner-commit")?;
                io::source_boundary(legacy, graph, generation, &record.ts)?;
                edge("legacy-commit")?;
                record.step = Step::Forwarded;
                record.tx_id = boundary;
                journal.push(record)?;
                journal.persist(token)?;
                edge("forwarded-record")?;
            }
        }
        if !published {
            // No partial set can reach publication, including on resume.
            for graph in &graphs {
                let record = journal.last(&set_id, graph).unwrap();
                if record.step != Step::Forwarded
                    || current_digest(owner, graph)? != record.legacy_current_digest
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
                journal.push(record)?;
                journal.persist(token)?;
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
                    legacy_current_digest: r.legacy_current_digest.clone(),
                    owner_restart_tx: r.tx_id,
                }
            })
            .collect(),
    })
}
