//! Read-only native route proof, separate from signatures over declarations.
use super::*;

/// Retained native route evidence plus the immutable signed handoff.
/// Does not certify historical base/preimage or loaded-profile truth.
#[derive(Debug)]
pub struct RouteBound {
    evidence: Authenticated,
    nonce: String,
    transaction: i64,
}

impl Authenticated {
    /// Bind to an actual positive native attested-write transaction. Every
    /// touched slot must be present in its signed proposal. Credential principal
    /// comes from native transaction provenance, NEVER `challenge.actor`.
    ///
    /// This is a point read in its own deferred snapshot, not a writer reservation or
    /// complete-population reader. Current credential validity, enrollment and
    /// replay settlement are independent. No nonce is spent or datum written.
    ///
    /// # Errors
    /// Refuses foreign lineage, absent/forged/receipt-only settlement, a wrong
    /// tx/source/principal/graph, or slots outside the authenticated proposal.
    pub fn bind_native_receipt(
        self,
        store: &Store,
        nonce: &str,
        expected_transaction: i64,
    ) -> Result<RouteBound> {
        // Own a deferred read snapshot; never join an existing writer or leave
        // a snapshot pinned while the future consumer works on its sink.
        if !store.conn.is_autocommit() {
            return Err(refuse());
        }
        let snapshot = store.conn.unchecked_transaction()?;
        let proof = self.bind_in_snapshot(store, nonce, expected_transaction)?;
        snapshot.commit()?;
        Ok(proof)
    }

    fn bind_in_snapshot(
        self,
        store: &Store,
        nonce: &str,
        expected_transaction: i64,
    ) -> Result<RouteBound> {
        let scope = &self.prepared.binding.scope;
        if nonce.len() != 64
            || !nonce
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || expected_transaction <= 0
            || store.store_id()? != scope.store
            || store.log_epoch()? != scope.epoch
        {
            return Err(refuse());
        }
        let (receipt, tx) = store.attest_receipt(nonce)?.ok_or_else(refuse)?;
        let transaction = store
            .get_transaction(expected_transaction)?
            .ok_or_else(refuse)?;
        let principal = store
            .transaction_auth(expected_transaction)?
            .ok_or_else(refuse)?;
        let challenge = &receipt.challenge;
        if tx != Some(expected_transaction)
            || transaction.source.as_deref() != Some(crate::store::attested_write::SOURCE)
            || principal.principal != scope.principal
            || principal.credential_id.as_deref() != Some(self.key_id.as_str())
            || challenge.domain != crate::store::attested_write::DOMAIN
            || challenge.nonce != nonce
            || challenge.audience != scope.store
            || challenge.proposal.graph != scope.graph
            || receipt.content_hash != crate::share::sha256(&challenge.message()?)
            || !store.attest_verify_receipt(nonce)?
            || self.prepared.slots.iter().any(|slot| {
                !challenge
                    .proposal
                    .datums
                    .iter()
                    .any(|d| d.s == slot.entity && d.p == slot.predicate)
            })
        {
            return Err(refuse());
        }
        for slot in &self.prepared.slots {
            let signed: Vec<_> = challenge
                .proposal
                .datums
                .iter()
                .filter(|d| d.s == slot.entity && d.p == slot.predicate)
                .collect();
            // Typed values and signed proposal order, not just a slot-name match.
            // The native challenge already bounds this materialized request.
            if serde_json::to_vec(&signed).map_err(|_| refuse())? != slot.delta {
                return Err(refuse());
            }
        }
        Ok(RouteBound {
            evidence: self,
            nonce: nonce.into(),
            transaction: expected_transaction,
        })
    }
}

impl RouteBound {
    /// Exact retained receipt locator and positive native data transaction.
    #[must_use]
    pub fn receipt(&self) -> (&str, i64) {
        (&self.nonce, self.transaction)
    }

    /// Digest includes every signed mapping/base/preimage/delta declaration.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.evidence.digest()
    }
}
