//! Signature-bound, immutable evidence transport, with no native writer caller.
//!
//! The registered key authenticates these bytes, NOT the truth of their declared
//! base/profile/preimages. Loaded-profile and native reservation verification
//! remain separate. No endpoint, enrollment, nonce spend or SQL write is added.
use super::{Binding, Prepared, Slot};
use crate::session_attestation::{
    self as attest, AttestationEnvelope, SignedBinding, WriteBinding,
};
use crate::{Error, Result, Store};
use sha2::{Digest, Sha256};
use std::io::Write;

/// Dedicated signed payload path; this is NOT an exposed HTTP endpoint.
pub const EVIDENCE_PATH: &str = "/__shadow__/owned-evidence/v1";
mod native_reads;
mod route;
pub use native_reads::{NativeReads, observed_profile_digest, slot_value_bytes};
pub use route::RouteBound;

const MAX_ENCODED_BYTES: usize = 20 * 1024 * 1024;

/// Private owned evidence whose complete content was signed by a registered key.
/// Not `Clone`, not deserializable, and not an admission or replay capability.
#[derive(Debug)]
pub struct Authenticated {
    prepared: Prepared,
    digest: [u8; 32],
    key_id: String,
    session: String,
}

fn refuse() -> Error {
    Error::CannotVerify("shadow evidence: route, lineage, principal or payload proof".into())
}

/// Streaming hash bounds encoding work without a second value-bearing buffer.
struct HashWriter {
    hash: Sha256,
    bytes: usize,
}
impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self.bytes.saturating_add(bytes.len());
        if self.bytes > MAX_ENCODED_BYTES {
            return Err(std::io::Error::other("shadow evidence encoding budget"));
        }
        self.hash.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Hash a validated owned handoff, not arbitrary caller JSON. Slot order is part
/// of this versioned encoding. Equal bytes replay equally; reordered slots do
/// not silently acquire the same identity. Every mapping and value byte binds.
fn content_digest(prepared: &Prepared) -> Result<[u8; 32]> {
    let mut out = HashWriter {
        hash: Sha256::new(),
        bytes: 0,
    };
    serde_json::to_writer(
        &mut out,
        &(
            "quipu-shadow-owned-evidence/v1",
            &prepared.binding,
            &prepared.slots,
        ),
    )
    .map_err(|_| refuse())?;
    Ok(out.hash.finalize().into())
}

fn payload<'a>(body: &'a str, audience: &'a str) -> SignedBinding<'a> {
    SignedBinding::Write(WriteBinding {
        method: "POST",
        path: EVIDENCE_PATH,
        content_type: "application/json",
        body_sha256: body,
        audience: Some(audience),
    })
}

impl Prepared {
    /// Signing digest of this exact bounded handoff. Use lowercase hex as the
    /// `body_sha256` of a v2 POST binding for [`EVIDENCE_PATH`], JSON content type
    /// and the receiving store's audience. This does not authenticate the input.
    ///
    /// # Errors
    /// Refuses an encoded-size overflow or a serialization failure.
    pub fn signing_digest(&self) -> Result<[u8; 32]> {
        content_digest(self)
    }
}

impl Authenticated {
    /// Verify evidence against this store's protected registry and live lineage.
    /// The sole supported declared route is `attested-write`; no wildcard.
    ///
    /// Uses native deferred verification: it NEVER consumes a nonce or reserves
    /// a writer. Repeated verification is allowed and is not deduplication.
    /// Replay/collision settlement belongs to the later durable sink contract.
    /// `now` comes from the trusted adapter, never the signed request body.
    ///
    /// # Errors
    /// Refuses missing/mixed/budget witnesses, foreign lineage, unsupported route,
    /// v1, expired/revoked/unregistered keys, principal drift or invalid signature.
    pub fn verify(
        store: &Store,
        base: &Binding,
        reservation: &Binding,
        slots: &[Slot],
        envelope: &AttestationEnvelope,
        now: u64,
    ) -> Result<Self> {
        let audience = store.store_id()?;
        if reservation.scope.route != "attested-write"
            || reservation.scope.store != audience
            || reservation.scope.epoch != store.log_epoch()?
            || envelope.version != attest::WRITE_V2
        {
            return Err(refuse());
        }
        let prepared = Prepared::bind(Some(base), reservation, slots).map_err(|_| refuse())?;
        let digest = prepared.signing_digest()?;
        let body = hex::encode(digest);
        let principal = attest::check_binding_deferred(
            store,
            envelope,
            &payload(&body, &audience),
            now,
            attest::ATTESTATION_SKEW_SECS,
        )
        .map_err(|_| refuse())?;
        if principal.agent != reservation.scope.principal {
            return Err(refuse());
        }
        Ok(Self {
            prepared,
            digest,
            key_id: principal.key_id,
            session: principal.session,
        })
    }

    /// Full mapping/preimage/base/delta digest, private replay input only.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Registered signing-key and session provenance, not a human identity.
    #[must_use]
    pub fn signer(&self) -> (&str, &str) {
        (&self.key_id, &self.session)
    }

    /// Consume proof to hand owned bytes to the future native reservation check.
    /// Calling this does not verify a loaded profile or authorize a write.
    #[must_use]
    pub fn into_prepared(self) -> Prepared {
        self.prepared
    }
}

#[cfg(test)]
#[path = "authenticated/tests.rs"]
mod tests;
