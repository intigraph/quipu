//! Bounded retained-value and executed-profile checks; no writer enrollment.
use super::*;
use crate::resolver_contract::ContextCoverage;
use crate::store::{ValidatorObservation, slot_read_batch::BatchReadLimits};
use crate::write_base::PreparedSlotReads;

/// Canonical visible RDF value set, independent of local interner IDs or row
/// order. These bytes do not encode transaction/valid-time coordinates: those
/// are separately bound by `NativeReads`. Original intervals and physical claim
/// digests remain native reader evidence, not inferred retention completeness.
///
/// # Errors
/// Refuses an unrenderable value or a value-byte budget overflow.
pub fn slot_value_bytes(store: &Store, facts: &[crate::Fact]) -> Result<Vec<u8>> {
    if facts.len() > 4096 {
        return Err(refuse());
    }
    let mut values = Vec::new();
    let mut size = 0usize;
    for fact in facts {
        let value = crate::rdf::value_to_term(store, &fact.value)?.to_string();
        size = size.saturating_add(value.len());
        if size > 4 * 1024 * 1024 {
            return Err(refuse());
        }
        values.push(value);
    }
    values.sort();
    values.dedup();
    let bytes = serde_json::to_vec(&values).map_err(|_| refuse())?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(refuse());
    }
    Ok(bytes)
}

/// Digest of the actual executed validator manifest, not caller shape text.
/// This version uses the complete manifest (including selection, options and
/// staged data); it is deliberately not a reusable cardinality mapping digest.
///
/// # Errors
/// Refuses missing, failed, unknown or oversized observations.
pub fn observed_profile_digest(observation: &ValidatorObservation) -> Result<[u8; 32]> {
    let manifest = observation.manifest()?;
    if observation.capture_error().is_some()
        || observation.gate_error().is_some()
        || observation.validator_conforms() != Some(true)
        || manifest.incremental.coverage != ContextCoverage::Complete
    {
        return Err(refuse());
    }
    // The capture already exists. Bound this adapter's canonicalization before
    // it allocates another buffer, including options and repeated context.
    let mut size = manifest
        .staged_graph
        .len()
        .saturating_add(manifest.combined_shapes.len())
        .saturating_add(manifest.combined_ontologies.len());
    for row in manifest
        .loaded_shapes
        .iter()
        .chain(&manifest.loaded_ontologies)
        .chain(&manifest.incremental.selected_shapes)
    {
        size = size
            .saturating_add(row.name.len())
            .saturating_add(row.version.len())
            .saturating_add(row.content.len());
    }
    for (key, value) in &manifest.implementation.options {
        size = size.saturating_add(key.len()).saturating_add(value.len());
    }
    for fact in &manifest.incremental.facts {
        size = size.saturating_add(fact.len());
    }
    size = size.saturating_add(
        manifest
            .incremental
            .write_shapes
            .as_ref()
            .map_or(0, Vec::len),
    );
    if size > 4 * 1024 * 1024 {
        return Err(refuse());
    }
    Ok(manifest.identity()?.0)
}

/// Immutable point-read result. It proves equality with bounded retained rows
/// and an actual validator execution at the observed head. It does NOT certify
/// complete retained history, class/ontology applicability, profile generation,
/// a native reservation, commit, route enrollment or live capture permission.
/// No Clone/deserializer or constructor lets callers supply the proof fields.
#[derive(Debug)]
pub struct NativeReads {
    evidence: Authenticated,
    base_tx: u64,
    head_tx: u64,
    valid_at: String,
    digest: [u8; 32],
    physical_claims: usize,
}

impl Authenticated {
    /// Compare signed base/preimage sets with the native bounded slot reader
    /// inside an existing snapshot. The caller retains ownership of it; this
    /// method neither opens nor releases a transaction or acquires a writer.
    /// Strict declared scope is required. The base hash is verified from native
    /// reconstructed values using `quipu-shadow-read-base/v1` and ordered pairs
    /// of (canonical slot, canonical value bytes), in request slot order.
    ///
    /// This version binds `profile.digest` to `observed_profile_digest`; other
    /// profile/mapping declarations remain unproved and must not be classified.
    ///
    /// # Errors
    /// Refuses autocommit, moved/foreign coordinates, missing declarations,
    /// scope/profile mismatch, changed values/hash or any physical read budget.
    pub fn bind_native_reads(
        self,
        store: &Store,
        reads: &PreparedSlotReads<'_>,
        observation: &ValidatorObservation,
    ) -> Result<NativeReads> {
        let snapshot = reads.writer_snapshot();
        let scope = &self.prepared.binding.scope;
        let coordinates = observation.coordinates().ok_or_else(refuse)?;
        let manifest = observation.manifest()?;
        if store.conn.is_autocommit()
            || reads.base().legacy_unbased
            || scope.store != snapshot.store_id
            || scope.epoch != snapshot.log_epoch
            || scope.graph != snapshot.graph
            || reads.touched().len() != self.prepared.slots.len()
            || coordinates.transaction != snapshot.head_tx
            || manifest.implementation.options.get("store_id") != Some(&scope.store)
            || self.prepared.binding.profile.digest != observed_profile_digest(observation)?
        {
            return Err(refuse());
        }
        // Reject foreign scope BEFORE looking up or reading any planned slot.
        // Prepared read plans are declarations and may have arbitrarily large
        // terms; only exact equality to the already bounded signed scope admits
        // them to the native reader.
        for (planned, declared) in reads.touched().iter().zip(&self.prepared.slots) {
            let subject = oxrdf::NamedNode::new(declared.entity.clone()).map_err(|_| refuse())?;
            if planned.subject != subject.to_string() || planned.predicate != declared.predicate {
                return Err(refuse());
            }
        }
        let graph = if scope.graph == crate::schema::ROOT_GRAPH_IRI {
            crate::schema::ROOT_GRAPH
        } else {
            store.lookup(&scope.graph)?.ok_or_else(refuse)?
        };
        if observation.graph() != graph {
            return Err(refuse());
        }
        let source = reads.base().source.ok_or_else(refuse)?;
        let batch = store.read_prepared_slot_batch(
            reads,
            BatchReadLimits {
                claims_per_read: 4096,
                bytes_per_read: 4 * 1024 * 1024,
                total_claims: 8192,
                total_bytes: 4 * 1024 * 1024,
            },
        )?;
        let mut reconstructed = Vec::new();
        let mut claim_digests = Vec::new();
        for (view, declared) in batch.slots.iter().zip(&self.prepared.slots) {
            let base = slot_value_bytes(store, &view.base)?;
            if base != declared.base || slot_value_bytes(store, &view.current)? != declared.preimage
            {
                return Err(refuse());
            }
            reconstructed.push((&view.slot, base));
            claim_digests.push(view.current_claims_digest);
        }
        let mut hash = Sha256::new();
        hash.update(b"quipu-shadow-read-base/v1\0");
        hash.update(serde_json::to_vec(&reconstructed).map_err(|_| refuse())?);
        let base_digest: [u8; 32] = hash.finalize().into();
        if base_digest != source.base_slice_hash.0 {
            return Err(refuse());
        }
        let valid_at = reads.base_cut().valid_at.as_deref().ok_or_else(refuse)?;
        let mut hash = Sha256::new();
        hash.update(b"quipu-shadow-native-reads/v1\0");
        hash.update(
            serde_json::to_vec(&(
                self.digest,
                reads.base().base_tx,
                snapshot.head_tx,
                valid_at,
                base_digest,
                claim_digests,
            ))
            .map_err(|_| refuse())?,
        );
        Ok(NativeReads {
            evidence: self,
            base_tx: reads.base().base_tx,
            head_tx: snapshot.head_tx,
            valid_at: valid_at.into(),
            digest: hash.finalize().into(),
            physical_claims: batch.physical_claims,
        })
    }
}

impl NativeReads {
    /// Bound cuts and physical scan cost; no retention coverage claim.
    #[must_use]
    pub fn coordinates(&self) -> (u64, u64, &str, usize) {
        (
            self.base_tx,
            self.head_tx,
            &self.valid_at,
            self.physical_claims,
        )
    }
    /// Identity binds the original signed payload, explicit cuts and claims.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    /// Original authenticated payload identity, kept distinct from read proof.
    #[must_use]
    pub fn evidence_digest(&self) -> [u8; 32] {
        self.evidence.digest()
    }
}
