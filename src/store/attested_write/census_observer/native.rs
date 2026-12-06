//! Process-minted native-writer evidence. No client-signed value can construct
//! this domain, and no deserializer can import process provenance.
//!
//! Captures remain private and incomplete: native staging does not enumerate
//! complete preimages or provide a loaded cardinality mapping generation.
use super::{CAPACITY, Completion, Observer, increment};
use crate::store::Datum;
use crate::store::attested_write::{Receipt, SOURCE};
use crate::types::Value;
use crate::{Error, Result, Store};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub(in crate::store::attested_write) mod input;
use input::{Input, Prepared};
use std::sync::atomic::AtomicU64;

pub mod durable;

#[cfg(test)]
mod reduced_cost;

/// Evidence tier of every record emitted by this process-only domain.
pub const EVIDENCE_TIER: &str = "capture-observed";
/// No native route currently supplies complete immediately-before preimages.
pub const PREIMAGE_GAP: &str = "preimage-not-materialized";

#[derive(Debug)]
struct Scope {
    store: String,
    epoch: String,
    generation: u64,
}

#[derive(Default)]
pub(super) struct Queue {
    scope: Option<Scope>,
    rows: Mutex<VecDeque<Capture>>,
}

/// Owned in-process handoff, minted only by the native write adapter. A native
/// receipt authenticates the transaction identity, not these preimage gaps.
/// No Clone, public constructor, deserializer or conversion from client proof.
///
/// ```compile_fail
/// use quipu::store::attested_write::census_observer::{native::Capture,
///     evidence::authenticated::Authenticated};
/// fn substitute(client: Authenticated) -> Capture { client.into() }
/// ```
///
/// ```compile_fail
/// use quipu::store::attested_write::census_observer::{native::Capture,
///     evidence::authenticated::Authenticated};
/// fn substitute(native: Capture) -> Authenticated { native.into() }
/// ```
#[derive(Debug)]
pub struct Capture {
    store: String,
    epoch: String,
    generation: u64,
    nonce: String,
    content_hash: String,
    graph: String,
    principal: Option<crate::transaction_auth::Identity>,
    incoming: Arc<Vec<Datum>>,
    completion: Completion,
}

/// Value-free report suitable for a later gap ledger. No complete input bundle
/// is available on this route, so no native merge class is asserted.
#[derive(Debug, serde::Serialize)]
pub struct Report {
    /// Explicit verifier domain, distinct from client-signed declarations.
    pub domain: &'static str,
    /// Always `capture-observed`, including unclassified records.
    pub evidence_tier: &'static str,
    /// Missing preimages remain an explicit gap, never an empty value set.
    pub unclassified_reason: &'static str,
    /// Number of owned native input datums, not a complete slot denominator.
    pub incoming_datums: usize,
    /// No authenticated exact historical base was available to this route.
    pub base_unknown: bool,
    /// No loaded mapping/applicability/generation witness was available.
    pub profile_unknown: bool,
}

/// Bounded native queue result; unavailable never means empty.
#[derive(Debug)]
pub enum Read {
    /// One owned private record, still requiring committed-receipt checking.
    Capture(Box<Capture>),
    /// The queue was read and is empty.
    Empty,
    /// Busy or poisoned queue.
    Unavailable,
}

/// Sealed pending capture; only native completion can finish it.
pub(in crate::store::attested_write) struct Pending(Capture);

fn refuse() -> Error {
    Error::CannotVerify("shadow native-writer receipt identity".into())
}

fn value_bytes(value: &Value) -> usize {
    match value {
        Value::Str(s) => s.len().saturating_add(1),
        Value::Bytes(b) => b.len().saturating_add(1),
        Value::Lang { lexical, lang } => lexical.len().saturating_add(lang.len()).saturating_add(3),
        Value::Typed { lexical, datatype } => lexical
            .len()
            .saturating_add(datatype.len())
            .saturating_add(3),
        // This finite capture route does not admit recursive triple values.
        Value::Triple(_) => usize::MAX,
        Value::Ref(_) | Value::Int(_) | Value::Float(_) => 9,
        Value::Bool(_) => 2,
    }
}

impl Observer {
    /// Prepare an explicit finite attested-write generation outside any writer
    /// transaction. This does not attach the observer to any production route.
    /// The lineage is checked again by the consumer after native completion.
    ///
    /// # Errors
    /// Refuses an active transaction, zero generation or unreadable lineage.
    pub fn prepare_native_capture(store: &Store, generation: u64) -> Result<Self> {
        if !store.conn.is_autocommit() || generation == 0 {
            return Err(refuse());
        }
        Ok(Self {
            native: Queue {
                scope: Some(Scope {
                    store: store.store_id()?,
                    epoch: store.log_epoch()?,
                    generation,
                }),
                rows: Mutex::new(VecDeque::new()),
            },
            ..Self::default()
        })
    }

    /// Consume bounded private native evidence without waiting. No store reads
    /// or classification occur under the native writer reservation.
    #[must_use]
    pub fn try_take_native(&self) -> Read {
        match self.native.rows.try_lock() {
            Ok(mut rows) => rows
                .pop_front()
                .map_or(Read::Empty, |row| Read::Capture(Box::new(row))),
            Err(_) => Read::Unavailable,
        }
    }
}

/// Called only with receipt and datums already materialized by native admission.
/// Budget checks precede header clones. The native input is moved, not copied.
/// No SQL, callback, allocation of a payload holder or wait enters this handoff.
pub(in crate::store::attested_write) fn capture(
    receipt: &Receipt,
    datums: Vec<Datum>,
    prepared: &mut Prepared,
) -> (Input, Option<Pending>) {
    let Some(observer) = super::current() else {
        return (Input::Owned(datums), None);
    };
    let Some(scope) = observer.native.scope.as_ref() else {
        return (Input::Owned(datums), None);
    };
    // Stage owns the existing datum-count drop counter.
    if datums.len() > 64 {
        return (Input::Owned(datums), None);
    }
    let mut size = 0usize;
    for d in &datums {
        size = size
            .saturating_add(value_bytes(&d.value))
            .saturating_add(d.valid_from.len())
            .saturating_add(d.valid_to.as_ref().map_or(0, String::len));
    }
    let mut principal = crate::transaction_auth::current_identity();
    if let Some(identity) = principal.as_mut() {
        // Retain provenance strings, never a live nonce-settlement capability.
        identity.attestation = Default::default();
    }
    let metadata = scope
        .store
        .len()
        .saturating_add(scope.epoch.len())
        .saturating_add(receipt.challenge.proposal.graph.len())
        .saturating_add(receipt.challenge.nonce.len())
        .saturating_add(receipt.content_hash.len())
        .saturating_add(principal.as_ref().map_or(0, |p| {
            p.principal.len() + p.auth_class.len() + p.credential_id.as_ref().map_or(0, String::len)
        }));
    if scope.store != receipt.challenge.audience || size > 4 * 1024 * 1024 || metadata > 4096 {
        increment(&observer.dropped);
        return (Input::Owned(datums), None);
    }
    let incoming = match prepared.share(datums) {
        Ok(incoming) => incoming,
        Err(datums) => {
            increment(&observer.dropped);
            return (Input::Owned(datums), None);
        }
    };
    let write = Input::Shared(Arc::clone(&incoming));
    #[cfg(test)]
    let incoming = if input::COPY_INPUT.with(std::cell::Cell::get) {
        Arc::new(incoming.as_ref().clone())
    } else {
        incoming
    };
    let pending = Pending(Capture {
        store: receipt.challenge.audience.clone(),
        epoch: scope.epoch.clone(),
        generation: scope.generation,
        nonce: receipt.challenge.nonce.clone(),
        content_hash: receipt.content_hash.clone(),
        graph: receipt.challenge.proposal.graph.clone(),
        principal,
        incoming,
        completion: Completion::Unknown,
    });
    (write, Some(pending))
}

impl Queue {
    pub(super) fn finish(&self, pending: Pending, completion: Completion, dropped: &AtomicU64) {
        let mut capture = pending.0;
        capture.completion = completion;
        if let Ok(mut rows) = self.rows.try_lock()
            && rows.len() < CAPACITY
        {
            rows.push_back(capture);
            return;
        }
        increment(dropped);
    }
}

impl Capture {
    /// Emit an honest unclassified result for the separate consumer ledger.
    #[must_use]
    pub fn report(&self) -> Report {
        Report {
            domain: "native-writer",
            evidence_tier: EVIDENCE_TIER,
            unclassified_reason: PREIMAGE_GAP,
            incoming_datums: self.incoming.len(),
            base_unknown: true,
            profile_unknown: true,
        }
    }

    /// Every native record has this exact tier, including refused/unknown rows.
    #[must_use]
    pub fn evidence_tier(&self) -> &'static str {
        EVIDENCE_TIER
    }

    /// No complete preimage was materialized. This is an unclassified gap;
    /// an incoming assertion or effective change list is not an empty preimage.
    #[must_use]
    pub fn unclassified_reason(&self) -> &'static str {
        PREIMAGE_GAP
    }

    /// Native owned input only; identifiers remain local to this store/epoch.
    #[must_use]
    pub fn incoming(&self) -> &[Datum] {
        &self.incoming
    }

    /// Exact finite prepared generation; no durable enrollment claim.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Native settlement, independent of client response or post-commit hooks.
    #[must_use]
    pub fn completion(&self) -> Completion {
        self.completion
    }

    /// Verify the native receipt identity in a separate bounded point-read
    /// snapshot. This never promotes capture provenance to store-verified
    /// preimages, a historical base, profile mapping or durable enrollment.
    ///
    /// # Errors
    /// Refuses lineage/generation/receipt/transaction/principal mismatch,
    /// rollback, no-data, unknown settlement or an existing transaction.
    pub fn verify_receipt(&self, store: &Store, generation: u64) -> Result<()> {
        if !store.conn.is_autocommit() || generation == 0 || generation != self.generation {
            return Err(refuse());
        }
        let snapshot = store.conn.unchecked_transaction()?;
        self.verify_in_snapshot(store, generation)?;
        snapshot.commit()?;
        Ok(())
    }

    fn verify_in_snapshot(&self, store: &Store, generation: u64) -> Result<()> {
        let Completion::NativeRelease(tx) = self.completion else {
            return Err(refuse());
        };
        if store.conn.is_autocommit() || generation == 0 || generation != self.generation {
            return Err(refuse());
        }
        if tx <= 0 || store.store_id()? != self.store || store.log_epoch()? != self.epoch {
            return Err(refuse());
        }
        let (receipt, recorded_tx) = store.attest_receipt(&self.nonce)?.ok_or_else(refuse)?;
        let transaction = store.get_transaction(tx)?.ok_or_else(refuse)?;
        if recorded_tx != Some(tx)
            || receipt.content_hash != self.content_hash
            || receipt.challenge.audience != self.store
            || receipt.challenge.proposal.graph != self.graph
            || receipt.challenge.nonce != self.nonce
            || transaction.source.as_deref() != Some(SOURCE)
            || store.transaction_auth(tx)? != self.principal
            || !store.attest_verify_receipt(&self.nonce)?
        {
            return Err(refuse());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod paired;
