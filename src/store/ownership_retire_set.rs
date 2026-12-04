//! Exact set evidence for the existing reserve/retire direction. Never
//! constructs a single-graph Catalog with repeated physical routes.
use super::*;
use crate::error::{Error, GraphSetRetireReason as Reason};
use crate::graph_catalog::GraphSetCatalog;
use crate::store::set_prepare::Phase;
use std::collections::BTreeSet;

/// Exact bytes of the prepared, routed catalog and its retirement successor.
/// Both digests become part of the deterministic witness request. A retry
/// must supply these bytes again; no cached successful preflight is accepted.
#[derive(Clone, Copy, Debug)]
pub struct SetRetirement<'a> {
    /// Routed catalog whose digest is sealed in the preparation journal.
    pub current: &'a [u8],
    /// Revision R+1, moving exactly the retired members to legacy.
    pub next: &'a [u8],
}

fn refuse(reason: Reason, detail: impl std::fmt::Display) -> Error {
    Error::GraphSetRetirement {
        reason,
        detail: detail.to_string(),
    }
}

pub(super) fn member_error(req: &RetireRequest<'_, impl Objects>, graph: &str, e: Error) -> Error {
    if req.graph_set.is_some() {
        refuse(
            Reason::UnprovenMember {
                graph: graph.into(),
            },
            e,
        )
    } else {
        e
    }
}

fn same_physical(a: &Catalog, b: &Catalog) -> bool {
    a.revision() == b.revision()
        && a.legacy_store_id() == b.legacy_store_id()
        && a.legacy_participant() == b.legacy_participant()
        && a.routes().eq(b.routes())
}

pub(super) fn members(
    req: &RetireRequest<'_, impl Objects>,
    source: &Authority,
    lock: &OwnerLock,
) -> Result<Option<Vec<(String, u64)>>> {
    let journal = lock
        .prepared_set()
        .map_err(|e| refuse(Reason::Journal, e))?;
    let Some(evidence) = req.graph_set else {
        return if journal.is_some() {
            Err(refuse(
                Reason::MissingEvidence,
                "prepared sets require set-aware retirement",
            ))
        } else {
            Ok(None)
        };
    };
    let journal = journal.ok_or_else(|| refuse(Reason::Journal, "missing preparation journal"))?;
    if journal.phase != Phase::AwaitingAdmission {
        return Err(refuse(Reason::Journal, "preparation did not complete"));
    }
    let current =
        GraphSetCatalog::from_json(evidence.current).map_err(|e| refuse(Reason::Catalog, e))?;
    let next = GraphSetCatalog::from_json(evidence.next).map_err(|e| refuse(Reason::Catalog, e))?;
    if !same_physical(current.physical(), req.current)
        || !same_physical(next.physical(), req.next)
        || journal.catalog_sha256 != hex::encode(Sha256::digest(evidence.current))
        || journal.catalog_revision != req.current.revision()
        || journal.destination.store_id != source.store_id
        || journal.destination.log_epoch != source.epoch
    {
        return Err(refuse(
            Reason::Catalog,
            "catalog bytes or journal pins differ",
        ));
    }
    let owner = req
        .current
        .routes()
        .find(|r| r.store_id == source.store_id)
        .ok_or_else(|| refuse(Reason::Catalog, "catalog does not route the prepared owner"))?;
    let graphs = current
        .owner_graphs(&owner.graph)
        .map_err(|e| refuse(Reason::Catalog, e))?;
    if graphs
        != journal
            .members
            .iter()
            .map(|m| m.graph.as_str())
            .collect::<Vec<_>>()
        || owner.generation != journal.route_generation
        || owner.log_epoch != journal.destination.log_epoch
    {
        return Err(refuse(
            Reason::Catalog,
            "journal membership or generation drift",
        ));
    }
    let legacy = req
        .current
        .legacy_participant()
        .ok_or_else(|| refuse(Reason::Catalog, "missing legacy pin"))?;
    let legacy_path = req
        .legacy_db
        .to_str()
        .ok_or_else(|| refuse(Reason::Catalog, "legacy path is not UTF-8"))?;
    let live = Store::open_read_only(legacy_path)?;
    let (_, db) = database(req.legacy_db)?;
    if live.store_id()? != journal.source.store_id
        || live.log_epoch()? != journal.source.log_epoch
        || db.device != journal.source.device
        || db.inode != journal.source.inode
        || legacy.store_id != journal.source.store_id
        || legacy.log_epoch != journal.source.log_epoch
        || req.next.legacy_participant() != Some(legacy)
        || req.next.legacy_store_id() != req.current.legacy_store_id()
    {
        return Err(refuse(Reason::Catalog, "legacy binding changed"));
    }
    // Preserve every unrelated physical and logical route. ROOT remains in
    // legacy; only this exact member set may be added to legacy membership.
    if !req
        .current
        .routes()
        .filter(|r| r.store_id != source.store_id)
        .eq(req.next.routes())
    {
        return Err(refuse(Reason::Catalog, "unrelated owner route changed"));
    }
    for route in req.next.routes() {
        if current.owner_graphs(&route.graph)? != next.owner_graphs(&route.graph)? {
            return Err(refuse(Reason::Catalog, "unrelated set membership changed"));
        }
    }
    let root = crate::schema::ROOT_GRAPH_IRI;
    let mut expected: BTreeSet<_> = current.owner_graphs(root)?.into_iter().collect();
    expected.extend(graphs.iter().copied());
    if expected != next.owner_graphs(root)?.into_iter().collect() {
        return Err(refuse(
            Reason::Catalog,
            "successor must move exactly the retired set to legacy",
        ));
    }
    Ok(Some(
        graphs
            .into_iter()
            .map(|g| (g.into(), owner.generation))
            .collect(),
    ))
}
