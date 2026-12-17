//! Bounded current execution evidence, looked up by one exact receipt.
//!
//! The reader answers one question for ONE committed named graph at ONE
//! pinned snapshot: which single entity carries this exact receipt, and what
//! result and target revision did a trusted, authenticated writer record for
//! it in the same transaction? It either returns that one answer complete or
//! refuses with a reason. It never picks a "latest" row, never falls back to
//! ROOT or to other graphs, and never returns partial rows.
//!
//! Bounds, all enforced before any value is decoded:
//! - rows: each of the three slot reads fetches at most [`CANDIDATE_ROWS`]
//!   rows from a current-facts index; a second row is a conflict, not a choice;
//! - bytes: values longer than `max_value_bytes`, or a total above
//!   `max_total_bytes`, refuse without allocating the value;
//! - work and time: an SQLite progress handler interrupts the read after
//!   `max_vm_steps` virtual-machine steps or after `max_millis`.
//!
//! Writer provenance is the locally recorded `transaction_auth` principal.
//! The caller-declared `actor` and `source` columns are never trusted here.
//! The reader writes nothing and interns no terms.
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::params;

use super::Store;
use crate::{Error, Result, Value};

/// Hard cap on rows fetched per slot. Two is the least that can tell a
/// unique answer from a conflicting one.
pub const CANDIDATE_ROWS: i64 = 2;

/// Work, byte and time limits for one lookup.
#[derive(Clone, Copy, Debug)]
pub struct ReceiptEvidenceLimits {
    /// Largest single encoded value, the receipt included.
    pub max_value_bytes: usize,
    /// Largest sum of the three encoded values.
    pub max_total_bytes: usize,
    /// SQLite virtual-machine steps across every read of one lookup.
    pub max_vm_steps: u64,
    /// Wall-clock deadline for the whole lookup, in milliseconds.
    pub max_millis: u64,
}

impl Default for ReceiptEvidenceLimits {
    fn default() -> Self {
        Self {
            max_value_bytes: 4096,
            max_total_bytes: 16 * 1024,
            max_vm_steps: 200_000,
            max_millis: 250,
        }
    }
}

/// One exact-receipt question. Every IRI is resolved read-only.
#[derive(Clone, Debug)]
pub struct ReceiptEvidenceRequest<'a> {
    /// A registered committed named graph. ROOT and overlays are refused.
    pub graph: &'a str,
    /// Attribute IRI that carries the receipt literal.
    pub receipt_attribute: &'a str,
    /// Matched as a plain string literal, byte for byte.
    pub receipt: &'a str,
    /// Attribute IRI of the execution result.
    pub result_attribute: &'a str,
    /// Attribute IRI of the revision the execution targeted.
    pub revision_attribute: &'a str,
    /// Authenticated principals whose transactions count as evidence.
    pub trusted_writers: &'a [&'a str],
    /// Freshness window, canonical whole-second UTC (`YYYY-MM-DDTHH:MM:SSZ`).
    /// The evidence's valid-from must lie in `[fresh_from, now]`.
    pub fresh_from: &'a str,
    /// The caller's current instant; the reader keeps no clock.
    pub now: &'a str,
    /// Work, byte and time limits.
    pub limits: ReceiptEvidenceLimits,
}

/// A complete, unique, trusted, fresh answer at `head_tx`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptEvidence {
    /// Transaction head of the pinned snapshot the answer was read at.
    pub head_tx: i64,
    /// IRI of the one entity that carries the receipt.
    pub entity: String,
    /// The one current result value.
    pub result: Value,
    /// The one current target revision value.
    pub target_revision: Value,
    /// The single transaction that wrote all three slots.
    pub tx: i64,
    /// Authenticated principal recorded for `tx`.
    pub principal: String,
    /// Valid-from shared by all three slots.
    pub valid_from: String,
}

/// Which of the three evidence slots a refusal concerns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceSlot {
    /// The receipt literal itself.
    Receipt,
    /// The execution result.
    Result,
    /// The target revision.
    Revision,
}

/// Which bound a refused read hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceBound {
    /// A value or the value total exceeded its byte limit.
    Bytes,
    /// The virtual-machine step limit was reached.
    Work,
    /// The deadline passed.
    Time,
}

/// Why no answer was returned. Every variant means "do not act on this".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiptRefusal {
    /// The request itself is malformed.
    InvalidRequest(&'static str),
    /// The graph is not a registered committed named graph.
    UnknownGraph,
    /// No current fact carries the receipt in this graph.
    Absent,
    /// The receipt has no current value for a required slot.
    Incomplete(EvidenceSlot),
    /// More than one current row for a slot, whatever their order or age.
    Conflict(EvidenceSlot),
    /// The three slots were not written by one transaction.
    SplitProvenance,
    /// The transaction carries no authenticated principal, or an untrusted one.
    UntrustedWriter,
    /// The evidence is older than the freshness window.
    Stale,
    /// The evidence claims to be valid after `now`.
    NotYetValid,
    /// A work, byte or time bound was reached before the answer was known.
    OverBudget(EvidenceBound),
}

/// An answer, or the reason there is none.
pub type ReceiptAnswer = std::result::Result<ReceiptEvidence, ReceiptRefusal>;

struct Row {
    entity: i64,
    value: Option<Vec<u8>>,
    length: i64,
    tx: i64,
    valid_from: String,
}

const RECEIPT_ROWS: &str = "SELECT e, NULL, 0, tx, valid_from FROM facts INDEXED BY idx_active_vge \
     WHERE v = ?1 AND g = ?2 AND a = ?3 AND op = 1 AND valid_to IS NULL \
     ORDER BY e, tx LIMIT ?4";

const SLOT_ROWS: &str = "SELECT e, CASE WHEN length(v) <= ?4 THEN v END, length(v), tx, valid_from \
     FROM facts WHERE g = ?1 AND e = ?2 AND a = ?3 AND op = 1 AND valid_to IS NULL \
     ORDER BY v LIMIT ?5";

const OK: u8 = 0;
const WORK: u8 = 1;
const TIME: u8 = 2;

fn canonical(time: &str) -> bool {
    time.len() == 20 && crate::time::normalize_rfc3339_utc(time).as_deref() == Some(time)
}

fn validate(req: &ReceiptEvidenceRequest<'_>) -> std::result::Result<(), ReceiptRefusal> {
    let invalid = ReceiptRefusal::InvalidRequest;
    if req.receipt.is_empty() {
        return Err(invalid("empty receipt"));
    }
    if req.receipt.len() > req.limits.max_value_bytes {
        return Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes));
    }
    if req.trusted_writers.is_empty() {
        return Err(invalid("no trusted writers"));
    }
    if !canonical(req.now) || !canonical(req.fresh_from) || req.fresh_from > req.now {
        return Err(invalid("freshness window is not canonical UTC"));
    }
    Ok(())
}

impl Store {
    /// Look up the current execution evidence for one exact receipt.
    ///
    /// `Ok(Err(_))` is a refusal; `Err(_)` is a storage failure. Both mean the
    /// caller has no evidence.
    pub fn receipt_evidence(&self, req: &ReceiptEvidenceRequest<'_>) -> Result<ReceiptAnswer> {
        if let Err(refusal) = validate(req) {
            return Ok(Err(refusal));
        }
        let Some(g) = self.lookup(req.graph)? else {
            return Ok(Err(ReceiptRefusal::UnknownGraph));
        };
        if g == 0 || self.graph_class(g)?.as_deref() != Some("committed") {
            return Ok(Err(ReceiptRefusal::UnknownGraph));
        }
        let terms = [
            self.lookup(req.receipt_attribute)?,
            self.lookup(req.result_attribute)?,
            self.lookup(req.revision_attribute)?,
        ];
        let [Some(receipt_a), result_a, revision_a] = terms else {
            return Ok(Err(ReceiptRefusal::Absent));
        };
        let state = Arc::new(AtomicU8::new(OK));
        self.install_bounds(req.limits, Arc::clone(&state))?;
        let answer = self.query_snapshot(|head| {
            self.bounded_lookup(req, g, receipt_a, result_a, revision_a, head)
        });
        self.conn.progress_handler(0, None::<fn() -> bool>)?;
        match answer? {
            Err(Error::Sqlite(rusqlite::Error::SqliteFailure(e, _)))
                if e.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                let bound = match state.load(Ordering::SeqCst) {
                    TIME => EvidenceBound::Time,
                    _ => EvidenceBound::Work,
                };
                Ok(Err(ReceiptRefusal::OverBudget(bound)))
            }
            other => other,
        }
    }

    fn install_bounds(&self, limits: ReceiptEvidenceLimits, state: Arc<AtomicU8>) -> Result<()> {
        const STRIDE: u64 = 64;
        let steps = AtomicU64::new(0);
        let deadline = Instant::now() + Duration::from_millis(limits.max_millis);
        self.conn.progress_handler(
            STRIDE as i32,
            Some(move || {
                let done = steps.fetch_add(STRIDE, Ordering::Relaxed) + STRIDE;
                let reason = if done > limits.max_vm_steps {
                    WORK
                } else if Instant::now() >= deadline {
                    TIME
                } else {
                    return false;
                };
                state.store(reason, Ordering::SeqCst);
                true
            }),
        )?;
        Ok(())
    }

    fn evidence_rows(&self, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Row>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(args, |r| {
            Ok(Row {
                entity: r.get(0)?,
                value: r.get(1)?,
                length: r.get(2)?,
                tx: r.get(3)?,
                valid_from: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn slot(
        &self,
        g: i64,
        entity: i64,
        attribute: Option<i64>,
        which: EvidenceSlot,
        limits: ReceiptEvidenceLimits,
    ) -> Result<std::result::Result<Row, ReceiptRefusal>> {
        let Some(a) = attribute else {
            return Ok(Err(ReceiptRefusal::Incomplete(which)));
        };
        let max = i64::try_from(limits.max_value_bytes).unwrap_or(i64::MAX);
        let mut rows = self.evidence_rows(SLOT_ROWS, params![g, entity, a, max, CANDIDATE_ROWS])?;
        Ok(match rows.len() {
            0 => Err(ReceiptRefusal::Incomplete(which)),
            1 if rows[0].value.is_none() => Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes)),
            1 => Ok(rows.remove(0)),
            _ => Err(ReceiptRefusal::Conflict(which)),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn bounded_lookup(
        &self,
        req: &ReceiptEvidenceRequest<'_>,
        g: i64,
        receipt_a: i64,
        result_a: Option<i64>,
        revision_a: Option<i64>,
        head: i64,
    ) -> Result<ReceiptAnswer> {
        let receipt = Value::Str(req.receipt.to_owned()).to_bytes();
        let rows =
            self.evidence_rows(RECEIPT_ROWS, params![receipt, g, receipt_a, CANDIDATE_ROWS])?;
        let anchor = match rows.as_slice() {
            [] => return Ok(Err(ReceiptRefusal::Absent)),
            [one] => one,
            _ => return Ok(Err(ReceiptRefusal::Conflict(EvidenceSlot::Receipt))),
        };
        let limits = req.limits;
        let result = match self.slot(g, anchor.entity, result_a, EvidenceSlot::Result, limits)? {
            Ok(row) => row,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let revision =
            match self.slot(g, anchor.entity, revision_a, EvidenceSlot::Revision, limits)? {
                Ok(row) => row,
                Err(refusal) => return Ok(Err(refusal)),
            };
        let total = receipt.len() as i64 + result.length + revision.length;
        if total > i64::try_from(limits.max_total_bytes).unwrap_or(i64::MAX) {
            return Ok(Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes)));
        }
        if result.tx != anchor.tx || revision.tx != anchor.tx {
            return Ok(Err(ReceiptRefusal::SplitProvenance));
        }
        let principal = match self.transaction_auth(anchor.tx)? {
            Some(id) if req.trusted_writers.contains(&id.principal.as_str()) => id.principal,
            _ => return Ok(Err(ReceiptRefusal::UntrustedWriter)),
        };
        if result.valid_from != anchor.valid_from || revision.valid_from != anchor.valid_from {
            return Ok(Err(ReceiptRefusal::SplitProvenance));
        }
        // An instant that cannot be ordered cannot be shown to be fresh.
        if !canonical(&anchor.valid_from) {
            return Ok(Err(ReceiptRefusal::Stale));
        }
        if anchor.valid_from.as_str() > req.now {
            return Ok(Err(ReceiptRefusal::NotYetValid));
        }
        if anchor.valid_from.as_str() < req.fresh_from {
            return Ok(Err(ReceiptRefusal::Stale));
        }
        let decode = |row: Row| Value::from_bytes(&row.value.unwrap_or_default());
        Ok(Ok(ReceiptEvidence {
            head_tx: head,
            entity: self.resolve(anchor.entity)?,
            tx: anchor.tx,
            valid_from: anchor.valid_from.clone(),
            principal,
            result: decode(result)?,
            target_revision: decode(revision)?,
        }))
    }
}

#[cfg(test)]
#[path = "receipt_evidence_tests.rs"]
mod tests;
