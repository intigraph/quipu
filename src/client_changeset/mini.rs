//! A mini-Quipu's local work as one signed `quipu-changeset-v1` proposal, for
//! a mini whose home cannot be reached through the same-host owner path (a
//! remote agent). It adds no transport, credential, key or trust root: the
//! caller holds its own signing key, and home admits the result only through
//! [`super::master::admit`] under an owner-issued grant.
//!
//! The frozen base is the home member journal at the mini's cut, acquired with
//! the mini. It is checked against the mini's own registry entry (home lineage,
//! epoch, cut, pinned shapes and base digest) before anything is prepared, so a
//! base from another fork or cut refuses here as well as at home.
//!
//! The mini writer's declarations travel as carried evidence, never authority:
//! the origin transactions of every proposed insert, read with the merge
//! carriage reader and scrubbed for an outward destination (`host` and
//! `session` removed), plus a `declarations_scrubbed` statement. They ride as
//! one extra changeset header line, which the body digest and therefore the
//! signature bind; the statement digest and envelope fields are unchanged.
//! Home refuses carriage that still holds an operational key or omits the
//! statement. Deleted values' origins are not traced (they name the cut).
//! # arming: library — no HTTP route or credential enrollment is armed.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    BaseJournal, ClientOverlay, PreparedChangeSet, ProposalIdentity, SignedChangeSet, digest,
    refuse,
};
use crate::schema::ROOT_GRAPH_IRI;
use crate::share_scrub::{
    ShareDestination, declarations_scrubbed, refuse_unscrubbed, scrub_declarations,
};
use crate::store::graph_owner::mini_fork::local::MiniQuipu;
use crate::store::graph_owner::mini_fork::{base_digest, member_journal_with_budget};
use crate::{Error, Result, Store};

/// The changeset header key carrying the scrubbed writer declarations.
pub const CARRIED_HEADER: &str = "carried-declarations";

/// One origin transaction of the mini, as carried evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedWriter {
    /// The local transaction's actor, verbatim.
    pub actor: Option<String>,
    /// The local transaction's source label, verbatim.
    pub source: Option<String>,
    /// Stored declarations after the outward scrub; `None` when unknown.
    pub declarations: Option<BTreeMap<String, String>>,
    /// `observed`, `unknown-no-row` or `unknown-no-table`, as on read.
    pub state: String,
}

/// The carried declarations and the manifest statement of what was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedDeclarations {
    /// Mini transactions that wrote a proposed insert, keyed by local tx id.
    pub transactions: BTreeMap<String, CarriedWriter>,
    /// Declaration keys removed before carriage: always `["host", "session"]`.
    pub declarations_scrubbed: Vec<String>,
}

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
    let prepared = attach(overlay.prepare(identity)?, &carried)?;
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

/// Bind `carried` into the body as one header line before the digest line,
/// and re-derive the body digest. The statement digest is unchanged.
///
/// # Errors
/// Refuses unscrubbed carriage, a body that already carries declarations, or
/// a body without the canonical digest line.
pub fn attach(
    mut prepared: PreparedChangeSet,
    carried: &CarriedDeclarations,
) -> Result<PreparedChangeSet> {
    check(carried)?;
    if header_value(&prepared.body)?.is_some() {
        return Err(refuse("the body already carries declarations"));
    }
    let json = serde_json::to_string(carried).map_err(|e| Error::Serialization(e.to_string()))?;
    let at = prepared
        .body
        .find("\n# digest: ")
        .ok_or_else(|| refuse("changeset body has no digest header"))?;
    prepared
        .body
        .insert_str(at + 1, &format!("# {CARRIED_HEADER}: {json}\n"));
    prepared.envelope.body_sha256 = digest(prepared.body.as_bytes());
    prepared.message()?;
    Ok(prepared)
}

/// The carried declarations a signed proposal binds, if any, after the
/// receiver half of the outward rule: unscrubbed carriage refuses.
///
/// # Errors
/// Refuses a malformed or repeated carriage header and unscrubbed carriage.
pub fn carried(proposal: &SignedChangeSet) -> Result<Option<CarriedDeclarations>> {
    let Some(json) = header_value(&proposal.body)? else {
        return Ok(None);
    };
    let carried: CarriedDeclarations =
        serde_json::from_str(json).map_err(|_| refuse("malformed carried declarations"))?;
    check(&carried)?;
    Ok(Some(carried))
}

fn check(carried: &CarriedDeclarations) -> Result<()> {
    if carried.declarations_scrubbed != declarations_scrubbed(&ShareDestination::Outward) {
        return Err(Error::PolicyDenied(
            "carried declarations must state that host and session were scrubbed".into(),
        ));
    }
    for writer in carried.transactions.values() {
        let declared = writer
            .declarations
            .as_ref()
            .map(|d| serde_json::to_value(d).map_err(|e| Error::Serialization(e.to_string())))
            .transpose()?;
        refuse_unscrubbed(false, declared.as_ref())?;
    }
    Ok(())
}

/// The carriage header's value, read from the leading comment block exactly
/// as the changeset parser reads headers.
fn header_value(body: &str) -> Result<Option<&str>> {
    let mut found = None;
    for line in body.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let Some(comment) = line.strip_prefix('#') else {
            break;
        };
        if let Some((key, value)) = comment.split_once(':')
            && key.trim() == CARRIED_HEADER
        {
            if found.is_some() {
                return Err(refuse("repeated carried declarations"));
            }
            found = Some(value.trim());
        }
    }
    Ok(found)
}
