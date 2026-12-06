//! Offline admission only: authenticate both files, fence legacy members and
//! seal their current state. No import, route publication or retirement.
#![cfg_attr(not(feature = "ownership-witness-s3"), allow(dead_code))]
use super::Store;
use crate::{Error, Result, graph_catalog::GraphSetCatalog};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

#[path = "set_admission_digest.rs"]
mod digest;
#[path = "set_admission_journal.rs"]
pub(crate) mod journal;
pub use digest::current_state_digest;
#[cfg(feature = "ownership-witness-s3")]
#[path = "set_admission_open.rs"]
mod open;
#[cfg(feature = "ownership-witness-s3")]
pub use open::{Admit, admit};
#[cfg(test)]
#[path = "set_admission_tests.rs"]
mod tests;

/// Machine-readable refusal; callers need not parse diagnostic prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Refusal {
    Membership,
    Identity,
    Preparation,
    Authentication,
    Busy,
    Journal,
    FenceBreach,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

pub(crate) fn refused(reason: Refusal, detail: impl std::fmt::Display) -> Error {
    Error::GraphSetAdmission {
        reason,
        detail: detail.to_string(),
    }
}

/// Validate the caller's declaration before opening any writable file.
fn membership(catalog: &GraphSetCatalog, graph: &str, declared: &[String]) -> Result<Vec<String>> {
    if catalog.member_is_routed(graph) != Some(true) {
        return Err(refused(Refusal::Membership, "select a routed set"));
    }
    let expected: Vec<String> = catalog
        .owner_graphs(graph)?
        .into_iter()
        .map(str::to_owned)
        .collect();
    let supplied: BTreeSet<_> = declared.iter().map(String::as_str).collect();
    if supplied.len() != declared.len() || supplied != expected.iter().map(String::as_str).collect()
    {
        return Err(refused(
            Refusal::Membership,
            "declaration must equal catalog membership exactly",
        ));
    }
    Ok(expected)
}

/// One durable edge at a time; the callback is an internal crash-test seam.
#[allow(clippy::too_many_arguments)]
fn run(
    legacy: &Store,
    owner: &Store,
    bytes: &[u8],
    graph: &str,
    declared: &[String],
    journal_path: &Path,
    execute: bool,
    mut edge: impl FnMut() -> Result<()>,
) -> Result<Vec<journal::Record>> {
    for store in [legacy, owner] {
        if store
            .ownership_fence
            .as_ref()
            .and_then(|f| f.admitted())
            .is_none()
        {
            return Err(refused(
                Refusal::Authentication,
                "fresh S1 admission required for both files",
            ));
        }
        store.ensure_ownership_writable()?;
    }
    let catalog = GraphSetCatalog::from_json(bytes)?;
    let members = membership(&catalog, graph, declared)?;
    let route = catalog
        .physical()
        .routes()
        .find(|r| Some(r.graph.as_str()) == catalog.owner_key(graph))
        .unwrap();
    let source = catalog
        .physical()
        .legacy_participant()
        .ok_or_else(|| refused(Refusal::Identity, "explicit legacy pin required"))?;
    if legacy.store_id()? != source.store_id
        || legacy.log_epoch()? != source.log_epoch
        || owner.store_id()? != route.store_id
        || owner.log_epoch()? != route.log_epoch
        || source.store_id == route.store_id
    {
        return Err(refused(
            Refusal::Identity,
            "catalog differs from live file identities/epochs",
        ));
    }
    let prepared = owner
        .graph_set_prepare_status()?
        .ok_or_else(|| refused(Refusal::Preparation, "sealed preparation required"))?;
    if prepared.phase != super::set_prepare::Phase::AwaitingAdmission
        || prepared.catalog_sha256 != hex::encode(Sha256::digest(bytes))
        || prepared.source.store_id != source.store_id
        || prepared.source.log_epoch != source.log_epoch
        || prepared
            .members
            .iter()
            .map(|m| &m.graph)
            .collect::<Vec<_>>()
            != members.iter().collect::<Vec<_>>()
    {
        return Err(refused(
            Refusal::Preparation,
            "preparation does not seal this complete catalog set",
        ));
    }
    for store in [legacy, owner] {
        store
            .writer_lease
            .as_ref()
            .ok_or_else(|| refused(Refusal::Busy, "disk writer lease required"))?
            .claim_exclusive()
            .map_err(|e| refused(Refusal::Busy, e))?;
    }
    // Refuse non-RDF values before leaving any admission or fence evidence.
    for member in &members {
        current_state_digest(legacy, member)?;
    }
    legacy.routed_fence_inventory()?;
    let fences = legacy.routed_graph_fence_rows()?;
    for (member, revision, generation) in &fences {
        if members.contains(member)
            && (*revision, *generation) != (catalog.physical().revision(), route.generation)
        {
            return Err(refused(
                Refusal::FenceBreach,
                "existing fence has different pins",
            ));
        }
    }
    let set_id = hex::encode(Sha256::digest(bytes));
    let mut journal = journal::Journal::open(journal_path, execute)?;
    let mut records = journal.records.clone();
    for record in &records {
        if record.set_id != set_id
            || !members.contains(&record.member_graph_iri)
            || record.owner_file_epoch != route.log_epoch
        {
            return Err(refused(
                Refusal::Journal,
                "journal belongs to another set or epoch",
            ));
        }
        if !matches!(record.step, journal::Step::Admitted | journal::Step::Fenced) {
            return Err(refused(
                Refusal::Journal,
                "admission cannot resume a later lifecycle phase",
            ));
        }
        if record.step == journal::Step::Fenced {
            if record.legacy_current_digest.as_deref()
                != Some(current_state_digest(legacy, &record.member_graph_iri)?.as_str())
                || !fences.iter().any(|(g, _, _)| g == &record.member_graph_iri)
            {
                return Err(refused(
                    Refusal::FenceBreach,
                    "sealed legacy state or fence changed",
                ));
            }
            legacy.verify_routed_fence()?;
        }
    }
    if !execute {
        return Ok(records);
    }
    for member in &members {
        if records.iter().any(|r| r.member_graph_iri == *member) {
            continue;
        }
        let record = journal::Record {
            set_id: set_id.clone(),
            member_graph_iri: member.clone(),
            step: journal::Step::Admitted,
            legacy_current_digest: None,
            owner_file_epoch: route.log_epoch.clone(),
            tx_id: legacy.latest_tx_id()?,
            ts: crate::time::now_iso(),
        };
        journal.append(&record)?;
        records.push(record);
        edge()?;
    }
    for member in &members {
        let last = records
            .iter()
            .rev()
            .find(|r| r.member_graph_iri == *member)
            .unwrap();
        if last.step == journal::Step::Fenced {
            continue;
        }
        if last.step != journal::Step::Admitted {
            return Err(refused(
                Refusal::Journal,
                "admission cannot resume a later lifecycle phase",
            ));
        }
        let fence = legacy.ownership_fence.as_ref().unwrap();
        let permit = super::ownership_scope::CommitPermit::acquire(fence)?;
        permit.commit(|| {
            legacy.fence_routed_graph(member, catalog.physical().revision(), route.generation)
        })?;
        drop(permit);
        legacy.verify_routed_fence()?;
        edge()?;
        let record = journal::Record {
            step: journal::Step::Fenced,
            legacy_current_digest: Some(current_state_digest(legacy, member)?),
            tx_id: legacy.latest_tx_id()?,
            ts: crate::time::now_iso(),
            ..last.clone()
        };
        journal.append(&record)?;
        records.push(record);
        edge()?;
    }
    Ok(records)
}
