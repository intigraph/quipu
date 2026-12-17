//! Consumer-only adapter. No production issuer exists for the complete witness.
//! Neither a signed declaration nor a retained point read can mint one.
use super::*;
use crate::merge_core::SlotInput;
use crate::merge_core::census::{
    BaseEvidence, ObservationInput, SlotKey, SlotReport, observe_batch,
};
use crate::store::attested_write::census_observer::evidence::{Bound, Profile};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(super) struct Context {
    pub actor: String,
    pub timestamp: String,
    pub proposal_len: usize,
}

/// Sealed, owned post-commit evidence. Only disposable controls currently
/// supply this type. A future issuer must prove retained completeness, exact
/// reservation and normalized sides, and loaded mapping applicability. No
/// client constructor, deserialization, or conversion from a capture.
pub struct Witness {
    // Hash of the canonical verified record, including scope, revision,
    // position, retained receipt and native input with principal provenance.
    record: [u8; 32],
    base: Option<RetainedBase>,
    reservation: [u8; 32],
    profile: Profile,
    graph: String,
    graph_id: i64,
    slots: BTreeMap<(i64, i64), Slot>,
}

struct RetainedBase {
    tx: i64,
    reservation: [u8; 32],
    digest: [u8; 32],
}

struct Slot {
    profile: Profile,
    bound: Bound,
    class_id: i64,
    ontology_id: i64,
    // Absence of the immediate preimage cannot be encoded as an empty side.
    reservation: [u8; 32],
    sides: Option<SlotInput<String>>,
    previous_actor: String,
    previous_principal: String,
    previous_time: i64,
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    plan: SlotReport,
    class_id: i64,
    ontology_id: i64,
    same_declared_actor: bool,
    same_recorded_principal: bool,
    gap_seconds: i64,
}

impl Ledger {
    /// Join sealed evidence to verified captures after releasing the source
    /// snapshot. Missing evidence preserves the ordinary capture gap. Borrowed
    /// pairs beyond the committed cursor must be retained for the next page.
    ///
    /// # Errors
    /// Same source and sink checks as [`Self::consume`]. Refuses mismatched
    /// evidence and oversized output before advancing any part of the page.
    pub fn consume_with_witnesses(
        &mut self,
        store: &Store,
        inputs: &[(&Capture, Option<&Witness>)],
    ) -> Result<Outcome> {
        if !store.conn.is_autocommit() {
            return Err(refuse("independent source transaction required"));
        }
        if inputs.len() > MAX_ROWS {
            return Err(refuse("capture limit"));
        }
        let captures: Vec<_> = inputs.iter().map(|pair| pair.0).collect();
        let mut page = source::read(store, &self.binding, self.position()?, &captures)?;
        for record in &mut page.records {
            if let Some((capture, Some(witness))) = inputs
                .iter()
                .find(|(c, _)| c.nonce == record.position.nonce)
            {
                witness.apply(capture, record)?;
            }
        }
        self.commit(&page)
    }
}

impl Witness {
    fn apply(&self, capture: &Capture, record: &mut Record) -> Result<()> {
        let context = record
            .context
            .as_ref()
            .ok_or_else(|| refuse("missing capture"))?;
        if self.record != <[u8; 32]>::from(Sha256::digest(&record.payload)) {
            return Err(refuse("witness binding"));
        }
        let Some(base) = &self.base else {
            return Ok(());
        };
        let Some(principal) = &capture.principal else {
            return Ok(());
        };
        let Some(now) = crate::time::epoch_of_rfc3339(&context.timestamp) else {
            return Ok(());
        };
        if base.tx <= 0
            || base.tx >= record.position.tx
            || base.digest == [0; 32]
            || base.reservation != self.reservation
            || self.reservation == [0; 32]
            || self.profile.generation == 0
            || self.profile.digest == [0; 32]
            || self.profile.applicability == [0; 32]
            || self.graph != capture.graph
            || self.graph_id <= 0
            || principal.principal.is_empty()
            || context.actor.is_empty()
            || self.slots.is_empty()
            || self.slots.len() > MAX_ROWS
        {
            return Ok(());
        }
        // Native admission emits the signed proposal first, followed by
        // generated audit facts. The latter are outside this population.
        let Some(proposal) = capture.incoming.get(..context.proposal_len) else {
            return Ok(());
        };
        let touched: BTreeSet<_> = proposal.iter().map(|d| (d.entity, d.attribute)).collect();
        if !touched.iter().eq(self.slots.keys()) {
            return Ok(());
        }
        // Terms use the native typed encoding within this store and epoch.
        // Each proposed assertion must occur on the normalized incoming side.
        // Only open-ended assertions map onto the incoming current side.
        // Retractions, tombstones and bounded intervals stay unclassified.
        for datum in proposal {
            if datum.op != crate::types::Op::Assert || datum.valid_to.is_some() {
                return Ok(());
            }
            let slot = &self.slots[&(datum.entity, datum.attribute)];
            if slot
                .sides
                .as_ref()
                .and_then(|s| s.theirs.get(&hex::encode(datum.value.to_bytes())))
                != Some(&datum.valid_from)
            {
                return Ok(());
            }
        }
        let mut batch = BTreeMap::new();
        let mut gaps = Vec::new();
        for (&(entity, predicate), slot) in &self.slots {
            let (Some(input), Bound::Known(bound)) = (&slot.sides, slot.bound) else {
                return Ok(());
            };
            let Some(gap) = now.checked_sub(slot.previous_time).filter(|gap| *gap >= 0) else {
                return Ok(());
            };
            if slot.profile != self.profile
                || slot.reservation != self.reservation
                || input.card != crate::merge_core::Card::Many(bound)
                || slot.class_id <= 0
                || slot.ontology_id <= 0
                || slot.previous_actor.is_empty()
                || slot.previous_principal.is_empty()
            {
                return Ok(());
            }
            gaps.push(gap);
            batch.insert(
                SlotKey {
                    graph: self.graph_id,
                    entity,
                    predicate,
                },
                ObservationInput {
                    slot: input,
                    base: BaseEvidence::RetainedSnapshot,
                    shape_bound_known: true,
                },
            );
        }
        let (kind, rows) = match observe_batch(&batch, &context.timestamp) {
            Ok(plans) => (
                "classified",
                plans
                    .into_iter()
                    .zip(self.slots.values())
                    .zip(gaps)
                    .map(|((plan, slot), gap_seconds)| Row {
                        plan,
                        class_id: slot.class_id,
                        ontology_id: slot.ontology_id,
                        same_declared_actor: slot.previous_actor == context.actor,
                        same_recorded_principal: slot.previous_principal == principal.principal,
                        gap_seconds,
                    })
                    .collect::<Vec<_>>(),
            ),
            Err(_) => ("planning-refused", Vec::new()),
        };
        // Equal decisions can conceal different preimages or previous actors.
        // Include ordered private inputs in replay identity without storing them.
        let mut digest = Sha256::new();
        digest.update(b"quipu-shadow-sides/v1\0");
        if kind == "classified" {
            for (key, slot) in &self.slots {
                let sides = slot.sides.as_ref().ok_or_else(|| refuse("missing sides"))?;
                serde_json::to_writer(
                    &mut digest,
                    &(
                        key,
                        &sides.base,
                        &sides.ours,
                        &sides.theirs,
                        &sides.theirs_closed,
                        &slot.previous_actor,
                        &slot.previous_principal,
                        slot.previous_time,
                    ),
                )
                .map_err(|_| refuse("side encoding"))?;
            }
        }
        let payload = serde_json::to_vec(&(
            "quipu-shadow-plan/v1",
            self.record,
            base.tx,
            base.digest,
            self.reservation,
            &self.profile,
            kind,
            rows,
            hex::encode(digest.finalize()),
        ))
        .map_err(|_| refuse("plan encoding"))?;
        if payload.len() > MAX_ROW_BYTES {
            return Err(refuse("plan byte budget"));
        }
        record.kind = kind;
        record.payload = payload;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
