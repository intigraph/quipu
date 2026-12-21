//! Archive evidence is distinct from local merge receipts. Only authenticated
//! home lookup can confirm acceptance. The receipt has no offline signature.
use super::super::{local::writable, member_journal_with_budget, mini_fork_entry, refresh};
use super::{
    GraphSetOwner, Owner, Path, Retirement, Store, fence_writer, fenced, finish, retirement,
};
use crate::client_changeset::{
    ProposalIdentity, SignedChangeSet, digest, master::promotion::Outcome, mini,
};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

const PROMOTED: &str = "promoted";
const LEDGER: &str = "CREATE TABLE IF NOT EXISTS mini_quipu_promotions (
    name TEXT PRIMARY KEY, operation_id TEXT NOT NULL UNIQUE, evidence TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS mini_promotion_kept_u BEFORE UPDATE ON mini_quipu_promotions
BEGIN SELECT RAISE(ABORT, 'immutable promotion'); END;
CREATE TRIGGER IF NOT EXISTS mini_promotion_kept_d BEFORE DELETE ON mini_quipu_promotions
BEGIN SELECT RAISE(ABORT, 'immutable promotion'); END;";

fn mismatch() -> Error {
    Error::CannotVerify("archive promotion evidence mismatch".into())
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    proposal: SignedChangeSet,
    accepted: Outcome,
}

/// A receipt reconciled against a trusted home lookup, never deserialized.
pub struct Confirmed(Evidence);

impl Confirmed {
    /// The caller supplies the authenticated, lookup-only home transport and
    /// owner-pinned identity. Never use retained response bytes as the lookup.
    pub fn lookup(
        proposal: SignedChangeSet,
        signer: &str,
        public_key: &str,
        graph: &str,
        lookup: impl FnOnce(&SignedChangeSet) -> Result<Outcome>,
    ) -> Result<Self> {
        proposal.verify(public_key)?;
        let e = &proposal.envelope;
        if e.graph != graph
            || graph == "ROOT"
            || graph == crate::schema::ROOT_GRAPH_IRI
            || e.signer != signer
            || e.audience != e.store_id
            || proposal.changeset()?.is_empty()
        {
            return Err(mismatch());
        }
        mini::frozen_head(&proposal)?;
        let accepted = lookup(&proposal)?;
        accepted.verify(&proposal)?;
        let Outcome::Accepted { receipt, .. } = &accepted else {
            return Err(mismatch());
        };
        if receipt.public_key != public_key || receipt.accepted_at.is_empty() {
            return Err(mismatch());
        }
        Ok(Self(Evidence { proposal, accepted }))
    }

    /// Compare this with the retained decision before retiring.
    pub fn outcome(&self) -> &Outcome {
        &self.0.accepted
    }
}

impl Evidence {
    fn check(&self, home: &Store, r: &Retirement) -> Result<()> {
        let entry = mini_fork_entry(home, &r.name)?.ok_or_else(mismatch)?;
        let e = &self.proposal.envelope;
        let pin = mini::frozen_head(&self.proposal)?;
        if r.last_merge != PROMOTED
            || r.store_id != entry.store_id
            || pin.name != r.name
            || pin.tx != r.fenced_head
            || pin.log_epoch != entry.log_epoch
            || e.fork_id != format!("urn:quipu:mini:{}", entry.store_id)
            || entry.writable.as_slice() != std::slice::from_ref(&e.graph)
            || e.store_id != entry.base.store_id
            || e.log_epoch != entry.base.log_epoch
            || e.store_id != home.store_id()?
            || e.log_epoch != home.log_epoch()?
            || e.base_tx != entry.base.local_tx
            || e.shapes_hash != entry.shapes_hash
        {
            return Err(mismatch());
        }
        self.accepted.verify(&self.proposal)
    }
}

fn read(home: &Store, r: &Retirement) -> Result<Evidence> {
    let (operation, json): (String, String) = home.conn.query_row(
        "SELECT operation_id,evidence FROM mini_quipu_promotions WHERE name=?1",
        [&r.name],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let evidence: Evidence = serde_json::from_str(&json).map_err(|_| mismatch())?;
    if evidence.proposal.envelope.operation_id != operation {
        return Err(mismatch());
    }
    evidence.check(home, r)?;
    Ok(evidence)
}

/// Read the registered archive result without contacting home or replaying a write.
pub fn receipt(home: &Store, name: &str) -> Result<Option<Outcome>> {
    match retirement(home, name)? {
        Some(r) if r.last_merge == PROMOTED => Ok(Some(read(home, &r)?.accepted)),
        _ => Ok(None),
    }
}

/// Fence the exact signed head and commit evidence and retirement together.
pub fn retire_cold_on_legacy(
    home: &mut Store,
    path: &Path,
    name: &str,
    timestamp: &str,
    confirmed: &Confirmed,
) -> Result<Retirement> {
    let evidence = &confirmed.0;
    let proposal = &evidence.proposal;
    let e = &proposal.envelope;
    let entry = mini_fork_entry(home, name)?.ok_or_else(mismatch)?;
    let r = Retirement {
        name: name.into(),
        store_id: entry.store_id.clone(),
        last_merge: PROMOTED.into(),
        fenced_head: mini::frozen_head(proposal)?.tx,
    };
    evidence.check(home, &r)?;
    if let Some(prior) = retirement(home, name)? {
        if prior != r || read(home, &prior)? != *evidence {
            return Err(mismatch());
        }
        return Ok(prior);
    }
    refresh::check(home, name)?;
    let status: String = home.conn.query_row(
        "SELECT status FROM mini_quipu_forks WHERE name=?1",
        [name],
        |row| row.get(0),
    )?;
    if status != "open" || entry.last_merge.as_ref().is_some_and(|m| m.held > 0) {
        return Err(mismatch());
    }
    let mini = writable::open(path, &entry)?;
    let json = serde_json::to_string(evidence).map_err(|_| mismatch())?;
    // Persist the exact decision in the fence too. A crash between files
    // must not let another operation claim the same frozen transaction.
    let fence = Retirement {
        last_merge: format!("promoted:{}", digest(json.as_bytes())),
        ..r.clone()
    };
    if fenced(mini.store())?.is_none() {
        let base = member_journal_with_budget(home, e.base_tx, &e.graph, entry.base_row_budget)?;
        let rebuilt = mini::propose(
            &mini,
            base,
            ProposalIdentity {
                key_id: e.key_id.clone(),
                signer: e.signer.clone(),
                operation_id: e.operation_id.clone(),
                issued_at: e.issued_at.clone(),
                nonce: e.nonce.clone(),
            },
        )?
        .prepared;
        if rebuilt.envelope != *e || rebuilt.body != proposal.body {
            return Err(mismatch());
        }
    }
    fence_writer(mini.store(), &fence)?;
    drop(mini);
    finish(home, r, timestamp, |tx| {
        tx.execute_batch(LEDGER)?;
        tx.execute(
            "INSERT INTO mini_quipu_promotions(name,operation_id,evidence) VALUES(?1,?2,?3)",
            [name, &e.operation_id, &json],
        )?;
        Ok(())
    })
}

impl GraphSetOwner {
    /// Retire through the registered owner without a local merge.
    pub fn retire_promoted_mini(
        &self,
        path: &Path,
        name: &str,
        timestamp: &str,
        confirmed: &Confirmed,
    ) -> Result<Retirement> {
        let _admission = self.owner.admit()?;
        let mut store = self.owner.writer.owned()?;
        self.owner.placement.verify()?;
        Owner::check_identity(self.owner.catalog_route(), &store)?;
        retire_cold_on_legacy(&mut store, path, name, timestamp, confirmed)
    }
}
