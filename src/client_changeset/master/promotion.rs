//! Authenticated archive promotion and reconciliation of a frozen proposal.
use super::{ChangesetReceipt, SignedChangeSet};
#[cfg(unix)]
use super::{admit_reserved, grants, graph_base_journal, receipts};
use crate::Result;
use crate::changeset::{ChangeSet, Statement};
use crate::client_changeset::refuse;
use crate::share_merge::{Graph, by_slot, core};
#[cfg(unix)]
use crate::{
    Store,
    client_changeset::{digest, mini},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub proposal: SignedChangeSet,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Lookup,
    Apply,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRow {
    pub subject: String,
    pub predicate: String,
    pub base: Vec<String>,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Absent,
    Conflict {
        rows: Vec<DecisionRow>,
    },
    Accepted {
        receipt: Box<ChangesetReceipt>,
        inserted: Vec<String>,
        deleted: Vec<String>,
    },
}

impl Outcome {
    pub(super) fn accepted(receipt: ChangesetReceipt, cs: &ChangeSet) -> Self {
        Self::Accepted {
            receipt: Box::new(receipt),
            inserted: cs.inserts.iter().map(Statement::nquad).collect(),
            deleted: cs.deletes.iter().map(Statement::nquad).collect(),
        }
    }

    /// Bind a home response to the original immutable signed bytes.
    pub fn verify(&self, proposal: &SignedChangeSet) -> Result<()> {
        let Self::Accepted { receipt, .. } = self else {
            return Err(refuse("no accepted receipt"));
        };
        let e = &proposal.envelope;
        proposal.verify(&receipt.public_key)?;
        if receipt.operation_id != e.operation_id
            || receipt.fingerprint != proposal.fingerprint()?
            || receipt.store_id != e.store_id
            || receipt.log_epoch != e.log_epoch
            || receipt.signer != e.signer
            || receipt.key_id != e.key_id
            || receipt.verdict != "accepted"
            || receipt.accepted_tx <= e.base_tx
            || !crate::client_changeset::hash(&receipt.post_state_hash)
            || *self != Self::accepted(*receipt.clone(), &proposal.changeset()?)
        {
            return Err(refuse("promotion receipt mismatch"));
        }
        Ok(())
    }
}

pub(super) fn conflicts(plan: &core::Plan, base: &Graph, ours: &Graph, theirs: &Graph) -> Outcome {
    let mut b = by_slot(base);
    let mut o = by_slot(ours);
    let mut t = by_slot(theirs);
    let rows = plan
        .slots
        .iter()
        .filter(|(_, p)| p.held)
        .map(|(slot, _)| DecisionRow {
            subject: slot.0.clone(),
            predicate: slot.1.clone(),
            base: b.remove(slot).unwrap_or_default().into_iter().collect(),
            ours: o.remove(slot).unwrap_or_default().into_iter().collect(),
            theirs: t.remove(slot).unwrap_or_default().into_iter().collect(),
        })
        .collect();
    Outcome::Conflict { rows }
}

/// Home-owned principal to archive bindings. Never taken from tool arguments.
pub type Archives = BTreeMap<String, String>;

/// Reauthenticate even on receipt lookup. No ROOT or generic overlay admission.
#[cfg(unix)]
pub fn promote(store: &mut Store, archives: &Archives, request: &Request) -> Result<Outcome> {
    crate::transaction_auth::refuse_if_refused()?;
    crate::merge_ingress::require_remote_identity()?;
    let identity =
        crate::transaction_auth::current_identity().ok_or_else(|| refuse("missing identity"))?;
    let proposal = &request.proposal;
    let e = &proposal.envelope;
    if !store.conn.is_autocommit()
        || identity.principal != e.signer
        || archives.get(&identity.principal) != Some(&e.graph)
        || e.graph == "ROOT"
        || !grants::exact_graph(&e.graph)
    {
        return Err(refuse("expected authorized frozen archive mini"));
    }
    core::atomic(store, |store| {
        if e.store_id != store.store_id()?
            || e.log_epoch != store.log_epoch()?
            || e.audience != e.store_id
        {
            return Err(refuse("wrong promotion home"));
        }
        let cs = proposal.changeset()?;
        let key = grants::authorize(store, proposal, &cs)?;
        proposal.verify(&key)?;
        if mini::carried(proposal)?.is_none() || cs.is_empty() {
            return Err(refuse("missing mini carriage or changes"));
        }
        let pin = mini::frozen_head(proposal)?;
        let entry = crate::store::graph_owner::mini_fork::mini_fork_entry(store, &pin.name)?
            .ok_or_else(|| refuse("unregistered mini"))?;
        if e.fork_id != format!("urn:quipu:mini:{}", entry.store_id)
            || pin.log_epoch != entry.log_epoch
            || entry.writable.as_slice() != std::slice::from_ref(&e.graph)
            || entry.base.store_id != e.store_id
            || entry.base.log_epoch != e.log_epoch
            || entry.base.local_tx != e.base_tx
            || entry.shapes_hash != e.shapes_hash
        {
            return Err(refuse("proposal does not match registered cut"));
        }
        let result = match request.action {
            Action::Lookup => match receipts::lookup(store, &e.operation_id)? {
                Some(done) => Outcome::accepted(done, &cs),
                None => return Ok(Outcome::Absent),
            },
            Action::Apply => admit_reserved(store, proposal)?,
        };
        if let Outcome::Accepted { receipt, .. } = &result {
            result.verify(proposal)?;
            // Reconstruct the actual graph at commit, including after a lost reply.
            let after = graph_base_journal(store, receipt.accepted_tx, &e.graph)?.statements();
            let rendered = after
                .iter()
                .map(|s| format!("{} .\n", s.triple))
                .collect::<String>();
            if receipt.public_key != key
                || receipt.post_state_hash != digest(rendered.as_bytes())
                || cs.inserts.iter().any(|s| !after.contains(s))
                || cs.deletes.iter().any(|s| after.contains(s))
            {
                return Err(refuse("archive read-back mismatch"));
            }
        }
        Ok(result)
    })
}

/// Always reconcile first, including when restarted after an unknown outcome.
/// A failed lookup never authorizes a send. An apply is never retried here.
pub fn reconcile(
    proposal: &SignedChangeSet,
    mut send: impl FnMut(Action) -> Result<Outcome>,
) -> Result<Outcome> {
    match send(Action::Lookup)? {
        Outcome::Absent => (),
        prior @ Outcome::Accepted { .. } => {
            prior.verify(proposal)?;
            return Ok(prior);
        }
        Outcome::Conflict { .. } => return Err(refuse("unexpected lookup response")),
    }
    let reply = send(Action::Apply);
    if let Ok(conflict @ Outcome::Conflict { .. }) = reply {
        return Ok(conflict);
    }
    let confirmed = send(Action::Lookup)?;
    confirmed.verify(proposal)?;
    if let Ok(response) = reply
        && response != confirmed
    {
        return Err(refuse("inconsistent home receipt"));
    }
    Ok(confirmed)
}
