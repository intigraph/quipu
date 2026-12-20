//! Local mini access depends on the Unix graph owner.
use std::collections::{BTreeMap, BTreeSet};

use super::{CarriedDeclarations, CarriedWriter, attach};
use crate::client_changeset::{
    BaseJournal, ClientOverlay, PreparedChangeSet, ProposalIdentity, refuse,
};
use crate::schema::ROOT_GRAPH_IRI;
use crate::share_scrub::{ShareDestination, declarations_scrubbed, scrub_declarations};
use crate::store::graph_owner::mini_fork::local::MiniQuipu;
use crate::store::graph_owner::mini_fork::{base_digest, member_journal_with_budget};
use crate::{Result, Store};

/// A prepared, unsigned proposal and the carriage it binds.
#[derive(Debug, Clone)]
pub struct MiniProposal {
    /// Exact bytes to sign; the body includes the carriage header.
    pub prepared: PreparedChangeSet,
    /// The carriage as bound into the body.
    pub carried: CarriedDeclarations,
}

/// The persistent overlay identity of a mini: its own store lineage.
pub fn fork_id(mini: &MiniQuipu) -> String {
    format!("urn:quipu:mini:{}", mini.entry().store_id)
}

fn graph_id(store: &Store, iri: &str) -> Result<i64> {
    if iri == ROOT_GRAPH_IRI {
        return Ok(0);
    }
    store
        .committed_graph_id(iri)?
        .ok_or_else(|| refuse("writable member is absent from the mini"))
}

/// Prepare the mini's current head of its one writable member as a proposal
/// over `base`, the home member journal at the mini's cut.
///
/// # Errors
/// Refuses a retired mini, more than one writable member, a base that is not
/// this mini's fork base, or anything the overlay itself refuses.
pub fn propose(
    mini: &MiniQuipu,
    base: BaseJournal,
    identity: ProposalIdentity,
) -> Result<MiniProposal> {
    let entry = mini.entry();
    if crate::store::graph_owner::mini_fork::retire::fenced(mini.store())?.is_some() {
        return Err(refuse("the mini is retired"));
    }
    let [member] = entry.writable.as_slice() else {
        return Err(refuse(
            "a signed proposal covers exactly one writable member",
        ));
    };
    let graph = if member == ROOT_GRAPH_IRI {
        "ROOT"
    } else {
        member
    };
    if base.graph() != graph
        || base.store_id() != entry.base.store_id
        || base.log_epoch() != entry.base.log_epoch
        || base.base_tx() != entry.base.local_tx
        || base.shapes_hash != entry.shapes_hash
        || base_digest(&[&base])? != entry.base_digest
    {
        return Err(refuse("the base journal is not this mini's fork base"));
    }
    let head = mini.store().latest_tx_id()?;
    let current = member_journal_with_budget(mini.store(), head, member, entry.base_row_budget)?;
    let mut overlay = ClientOverlay::open(base, fork_id(mini))?;
    overlay.replace(current.rows().iter().map(|row| row.triple.clone()))?;
    let carried = carriage(mini.store(), graph_id(mini.store(), member)?, &overlay)?;
    let mut frozen = overlay.prepare(identity)?;
    let pin = super::FrozenHead {
        name: entry.name.clone(),
        log_epoch: entry.log_epoch.clone(),
        tx: head,
    };
    let json = serde_json::to_string(&pin).map_err(|_| refuse("invalid mini head"))?;
    frozen.body.insert_str(0, &format!("# mini-head: {json}\n"));
    let prepared = attach(frozen, &carried)?;
    Ok(MiniProposal { prepared, carried })
}

/// Carried writer declarations of every proposed insert, scrubbed outward.
fn carriage(mini: &Store, g: i64, overlay: &ClientOverlay) -> Result<CarriedDeclarations> {
    let mut written: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for statement in &overlay.changeset()?.inserts {
        let quad = statement.to_quad()?;
        written
            .entry((quad.subject.to_string(), quad.predicate.as_str().to_owned()))
            .or_default()
            .insert(quad.object.to_string());
    }
    let (_, carried) = crate::merge_carriage::carry_source(mini, g, &written)?;
    let destination = ShareDestination::Outward;
    let transactions = carried
        .transactions
        .into_iter()
        .map(|(tx, c)| {
            let declarations = c.declarations.map(|mut d| {
                scrub_declarations(&destination, &mut d);
                d
            });
            let writer = CarriedWriter {
                actor: c.actor,
                source: c.source,
                declarations,
                state: c.state,
            };
            (tx, writer)
        })
        .collect();
    Ok(CarriedDeclarations {
        transactions,
        declarations_scrubbed: declarations_scrubbed(&destination),
    })
}
