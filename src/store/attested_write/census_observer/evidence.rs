//! Owned, bounded handoff contract; no authentication, SQL or runtime enrollment.
//!
//! These inputs are declarations until a separately reviewed route adapter proves
//! their authority. Equality here prevents mixed witnesses; it does not verify a
//! signature, receipt, loaded profile, principal or historical read. There is no
//! production caller. In particular, the native observer remains unarmed.
use super::Completion;
use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
pub mod authenticated;

const MAX_SLOTS: usize = 64;
const MAX_OWNED_BYTES: usize = 4 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4096;

/// Exact private identity supplied by the future admitted route adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Scope {
    pub store: String,
    pub epoch: String,
    pub graph: String,
    pub principal: String,
    pub route: String,
    pub enrollment: u64,
    pub source_revision: [u8; 32],
}

/// Loaded profile AND applicability witness, never just shape-file bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Profile {
    pub digest: [u8; 32],
    pub generation: u64,
    pub applicability: [u8; 32],
}

/// Exact reservation identity to which separately prepared evidence is bound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Binding {
    pub scope: Scope,
    pub profile: Profile,
    pub reservation: [u8; 32],
    pub head: [u8; 32],
}

/// Unknown is distinct from a known unbounded cardinality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Bound {
    Unknown,
    Known(Option<usize>),
}

/// One already materialized slot; opaque value bytes need private custody.
/// No borrowed writer buffers or callbacks survive preparation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Slot {
    pub graph: String,
    pub entity: String,
    pub predicate: String,
    pub class: String,
    pub ontology: String,
    pub profile: Profile,
    pub bound: Bound,
    pub base: Vec<u8>,
    pub preimage: Vec<u8>,
    pub delta: Vec<u8>,
}

/// Missing witnesses refuse the whole candidate, never partially classify it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Refusal {
    MissingIdentity,
    BindingMismatch,
    MissingBase,
    MissingMapping,
    ProfileMismatch,
    UnknownBound,
    Budget,
    DuplicateSlot,
}

/// Value-bearing private evidence, not a value-free row or a durable receipt.
/// This is deliberately not Clone: native completion consumes the handoff.
#[derive(Debug)]
pub struct Prepared {
    binding: Binding,
    slots: Vec<Slot>,
}

/// Consumed native completion, still awaiting retained receipt verification.
#[derive(Debug)]
pub struct Completed {
    pub binding: Binding,
    pub slots: Vec<Slot>,
    pub completion: Completion,
}

impl Prepared {
    /// Bind preverified declarations and copy bounded, already owned inputs.
    ///
    /// The caller must separately authenticate both the prepared base binding
    /// and authoritative reservation. A matching arbitrary pair grants nothing.
    /// Budgets are checked before cloning, not after allocating an oversize copy.
    /// This function cannot access a Store, Connection, file or callback.
    ///
    /// # Errors
    /// Refuses any missing/mixed witness, unknown bound or whole-batch overflow.
    pub fn bind(
        prepared_base: Option<&Binding>,
        reservation: &Binding,
        slots: &[Slot],
    ) -> Result<Self, Refusal> {
        let base = prepared_base.ok_or(Refusal::MissingBase)?;
        if base != reservation {
            return Err(Refusal::BindingMismatch);
        }
        let scope = &reservation.scope;
        if [
            &scope.store,
            &scope.epoch,
            &scope.graph,
            &scope.principal,
            &scope.route,
        ]
        .iter()
        .any(|value| value.is_empty())
            || scope.enrollment == 0
            || scope.source_revision == [0; 32]
            || reservation.reservation == [0; 32]
            || reservation.head == [0; 32]
        {
            return Err(Refusal::MissingIdentity);
        }
        if reservation.profile.generation == 0
            || reservation.profile.digest == [0; 32]
            || reservation.profile.applicability == [0; 32]
        {
            return Err(Refusal::ProfileMismatch);
        }
        if slots.is_empty() || slots.len() > MAX_SLOTS {
            return Err(Refusal::Budget);
        }
        // Fixed-width fields plus length-prefix/count/type framing. The later
        // canonical row still requires its independent exact encoded-size gate.
        let mut metadata = 256_usize;
        for value in [
            &scope.store,
            &scope.epoch,
            &scope.graph,
            &scope.principal,
            &scope.route,
        ] {
            metadata = metadata.saturating_add(value.len()).saturating_add(8);
        }
        let mut owned = 0_usize;
        let mut keys = std::collections::BTreeSet::new();
        for slot in slots {
            if slot.profile != reservation.profile {
                return Err(Refusal::ProfileMismatch);
            }
            if !keys.insert((&slot.graph, &slot.entity, &slot.predicate)) {
                return Err(Refusal::DuplicateSlot);
            }
            if slot.graph != scope.graph
                || slot.entity.is_empty()
                || slot.predicate.is_empty()
                || slot.class.is_empty()
                || slot.ontology.is_empty()
            {
                return Err(Refusal::MissingMapping);
            }
            if slot.bound == Bound::Unknown {
                return Err(Refusal::UnknownBound);
            }
            metadata = metadata.saturating_add(128);
            for value in [
                &slot.graph,
                &slot.entity,
                &slot.predicate,
                &slot.class,
                &slot.ontology,
            ] {
                metadata = metadata.saturating_add(value.len()).saturating_add(8);
            }
            for value in [&slot.base, &slot.preimage, &slot.delta] {
                owned = owned.saturating_add(value.len());
            }
            if metadata > MAX_METADATA_BYTES || owned > MAX_OWNED_BYTES {
                return Err(Refusal::Budget);
            }
        }
        Ok(Self {
            binding: reservation.clone(),
            slots: slots.to_vec(),
        })
    }

    /// Native settlement is not client response or an authenticated receipt.
    /// Nonpositive declared data transactions remain unknown.
    #[must_use]
    pub fn finish(self, completion: Completion) -> Completed {
        Completed {
            binding: self.binding,
            slots: self.slots,
            completion: match completion {
                Completion::NativeRelease(tx) if tx <= 0 => Completion::Unknown,
                other => other,
            },
        }
    }
}

#[cfg(test)]
#[path = "evidence/tests.rs"]
mod tests;
