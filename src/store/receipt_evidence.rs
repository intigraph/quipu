//! Bounded current execution evidence, looked up by one exact receipt.
//!
//! The reader answers one question for ONE committed named graph at ONE
//! pinned snapshot: which single entity carries this exact receipt, and what
//! result and target revision did a trusted, authenticated writer record for
//! it in the same transaction? It either returns that one answer complete or
//! refuses with a reason. It never picks a "latest" row, never falls back to
//! ROOT or to other graphs, and never returns partial rows.
//!
//! Every database read, graph eligibility and term resolution included, runs
//! inside one read transaction pinned by the head read, so no part of the
//! answer can come from a different snapshot than `head_tx`.
//!
//! Bounds, all enforced before any value is decoded:
//! - rows: the exact receipt probe and each slot read fetch at most [`CANDIDATE_ROWS`]
//!   rows from a current-facts index; a second row is a conflict, not a choice;
//! - bytes: the receipt size is checked before encoding. Slot reads use
//!   `length(v)` before any value is fetched; each slot is checked against
//!   `max_value_bytes` and against what remains of `max_total_bytes`, and only
//!   the two unique, admitted values are ever materialised;
//! - work and time: the clock starts when the call starts. An SQLite progress
//!   handler counts every virtual-machine step of every read and interrupts at
//!   `max_vm_steps` or at the deadline, and the deadline is checked once more
//!   before an answer is returned.
//!
//! Writer provenance is the locally recorded `transaction_auth` principal.
//! The caller-declared `actor` and `source` columns are never trusted here.
//! The reader writes nothing and interns no terms.
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{MAIN_DB, OptionalExtension, TransactionState, params};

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
    /// SQLite virtual-machine steps across every read of one lookup, the
    /// snapshot head, graph and term reads included.
    pub max_vm_steps: u64,
    /// Wall-clock deadline for the whole call, in milliseconds, measured from
    /// entry and checked again before success.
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
    /// A caller transaction or unfinished cursor prevents a fresh snapshot.
    ActiveTransaction,
    /// The request is malformed, including attributes that resolve to one term.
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
    rowid: i64,
    length: i64,
    tx: i64,
    valid_from: String,
}

const RECEIPT_ROWS: &str = "SELECT e, rowid, length(v), tx, valid_from \
     FROM facts INDEXED BY idx_active_vge \
     WHERE v = ?1 AND g = ?2 AND a = ?3 AND op = 1 AND valid_to IS NULL \
     ORDER BY e, tx LIMIT ?4";

/// Measures each candidate with `length(v)`; the value itself is not fetched.
const SLOT_ROWS: &str = "SELECT e, rowid, length(v), tx, valid_from \
     FROM facts WHERE g = ?1 AND e = ?2 AND a = ?3 AND op = 1 AND valid_to IS NULL \
     ORDER BY v LIMIT ?4";

/// Fetches one admitted value, only if it still has the length it was admitted at.
const VALUE_AT: &str = "SELECT v FROM facts WHERE rowid = ?1 AND length(v) = ?2";

const TERM_ID: &str = "SELECT id FROM terms WHERE iri = ?1";
const GRAPH_CLASS: &str = "SELECT class FROM graphs WHERE g = ?1";

const OK: u8 = 0;
const WORK: u8 = 1;
const TIME: u8 = 2;

fn canonical(time: &str) -> bool {
    time.len() == 20 && crate::time::normalize_rfc3339_utc(time).as_deref() == Some(time)
}

/// Checks the request and returns the encoded receipt it will match.
fn validate(req: &ReceiptEvidenceRequest<'_>) -> std::result::Result<Vec<u8>, ReceiptRefusal> {
    let invalid = ReceiptRefusal::InvalidRequest;
    if req.receipt.is_empty() {
        return Err(invalid("empty receipt"));
    }
    if req.trusted_writers.is_empty() {
        return Err(invalid("no trusted writers"));
    }
    // Value::Str stores one tag byte followed by the UTF-8 bytes.
    let cap = req.limits.max_value_bytes.min(req.limits.max_total_bytes);
    if req.receipt.len().checked_add(1).is_none_or(|len| len > cap) {
        return Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes));
    }
    if !canonical(req.now) || !canonical(req.fresh_from) || req.fresh_from > req.now {
        return Err(invalid("freshness window is not canonical UTC"));
    }
    Ok(Value::Str(req.receipt.to_owned()).to_bytes())
}

/// The work and time budget of one call, started on entry.
struct Budget {
    state: Arc<AtomicU8>,
    deadline: Option<Instant>,
}

impl Budget {
    fn start(started: Instant, limits: ReceiptEvidenceLimits) -> Self {
        Self {
            state: Arc::new(AtomicU8::new(OK)),
            deadline: started.checked_add(Duration::from_millis(limits.max_millis)),
        }
    }

    /// The bound already reached, if any.
    fn spent(&self) -> Option<EvidenceBound> {
        match self.state.load(Ordering::SeqCst) {
            WORK => Some(EvidenceBound::Work),
            TIME => Some(EvidenceBound::Time),
            _ if self.deadline.is_some_and(|d| Instant::now() >= d) => Some(EvidenceBound::Time),
            _ => None,
        }
    }
}

fn interrupted(error: &Error) -> bool {
    matches!(error, Error::Sqlite(rusqlite::Error::SqliteFailure(e, _))
        if e.code == rusqlite::ErrorCode::OperationInterrupted)
}

impl Store {
    /// Look up the current execution evidence for one exact receipt.
    ///
    /// `Ok(Err(_))` is a refusal; `Err(_)` is a storage failure. Both mean the
    /// caller has no evidence.
    pub fn receipt_evidence(&self, req: &ReceiptEvidenceRequest<'_>) -> Result<ReceiptAnswer> {
        let started = Instant::now();
        // An unfinished SELECT can pin a snapshot in autocommit mode.
        // Conversely, a deferred BEGIN has no SQLite transaction state until first use.
        if self.conn.transaction_state(Some(MAIN_DB))? != TransactionState::None
            || !self.conn.is_autocommit()
        {
            return Ok(Err(ReceiptRefusal::ActiveTransaction));
        }
        let receipt = match validate(req) {
            Ok(encoded) => encoded,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let budget = Budget::start(started, req.limits);
        if let Some(bound) = budget.spent() {
            return Ok(Err(ReceiptRefusal::OverBudget(bound)));
        }
        let transaction = self.conn.unchecked_transaction()?;
        self.install_bounds(req.limits, &budget)?;
        // The head read is the first read: it pins the snapshot every later
        // read, graph and term lookups included, is answered from.
        let outcome = self.latest_tx_id().and_then(|head| {
            #[cfg(test)]
            tests::after_pin();
            self.pinned_lookup(req, &receipt, head)
        });
        // Released before the transaction ends, so COMMIT cannot be interrupted.
        let released = self.conn.progress_handler(0, None::<fn() -> bool>);
        transaction.commit()?;
        released?;
        match outcome {
            Err(e) if interrupted(&e) => Ok(Err(ReceiptRefusal::OverBudget(
                budget.spent().unwrap_or(EvidenceBound::Work),
            ))),
            Err(e) => Err(e),
            Ok(Ok(evidence)) => Ok(match budget.spent() {
                Some(bound) => Err(ReceiptRefusal::OverBudget(bound)),
                None => Ok(evidence),
            }),
            Ok(refusal) => Ok(refusal),
        }
    }

    /// Counts every VM step, so a short statement cannot escape accounting.
    fn install_bounds(&self, limits: ReceiptEvidenceLimits, budget: &Budget) -> Result<()> {
        let steps = AtomicU64::new(0);
        let state = Arc::clone(&budget.state);
        let deadline = budget.deadline;
        self.conn.progress_handler(
            1,
            Some(move || {
                let done = steps.fetch_add(1, Ordering::Relaxed) + 1;
                let reason = if done > limits.max_vm_steps {
                    WORK
                } else if deadline.is_some_and(|d| Instant::now() >= d) {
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

    /// Resolves a term in the pinned snapshot, bypassing the term cache.
    fn pinned_term(&self, iri: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached(TERM_ID)?;
        Ok(stmt.query_row(params![iri], |r| r.get(0)).optional()?)
    }

    fn evidence_rows(&self, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Row>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(args, |r| {
            Ok(Row {
                entity: r.get(0)?,
                rowid: r.get(1)?,
                length: r.get(2)?,
                tx: r.get(3)?,
                valid_from: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// One slot's unique row, admitted only if its length fits both the
    /// per-value cap and what remains of the total.
    fn slot(
        &self,
        (g, entity): (i64, i64),
        attribute: Option<i64>,
        which: EvidenceSlot,
        max_value: i64,
        remaining: &mut i64,
    ) -> Result<std::result::Result<Row, ReceiptRefusal>> {
        let Some(a) = attribute else {
            return Ok(Err(ReceiptRefusal::Incomplete(which)));
        };
        let mut rows = self.evidence_rows(SLOT_ROWS, params![g, entity, a, CANDIDATE_ROWS])?;
        Ok(match rows.len() {
            0 => Err(ReceiptRefusal::Incomplete(which)),
            1 if rows[0].length > max_value || rows[0].length > *remaining => {
                Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes))
            }
            1 => {
                *remaining -= rows[0].length;
                Ok(rows.remove(0))
            }
            _ => Err(ReceiptRefusal::Conflict(which)),
        })
    }

    fn admitted_value(&self, row: &Row) -> Result<Value> {
        let mut stmt = self.conn.prepare_cached(VALUE_AT)?;
        let bytes: Vec<u8> = stmt.query_row(params![row.rowid, row.length], |r| r.get(0))?;
        Value::from_bytes(&bytes)
    }

    fn pinned_lookup(
        &self,
        req: &ReceiptEvidenceRequest<'_>,
        receipt: &[u8],
        head: i64,
    ) -> Result<ReceiptAnswer> {
        let Some(g) = self.pinned_term(req.graph)? else {
            return Ok(Err(ReceiptRefusal::UnknownGraph));
        };
        let class: Option<String> = self
            .conn
            .prepare_cached(GRAPH_CLASS)?
            .query_row(params![g], |r| r.get(0))
            .optional()?;
        if g == 0 || class.as_deref() != Some("committed") {
            return Ok(Err(ReceiptRefusal::UnknownGraph));
        }
        let Some(receipt_a) = self.pinned_term(req.receipt_attribute)? else {
            return Ok(Err(ReceiptRefusal::Absent));
        };
        let result_a = self.pinned_term(req.result_attribute)?;
        let revision_a = self.pinned_term(req.revision_attribute)?;
        let ids = [Some(receipt_a), result_a, revision_a];
        if (0..3).any(|i| ids[i].is_some() && ids[i + 1..].contains(&ids[i])) {
            return Ok(Err(ReceiptRefusal::InvalidRequest(
                "evidence attributes resolve to one term",
            )));
        }
        let limits = req.limits;
        let max_value = i64::try_from(limits.max_value_bytes).unwrap_or(i64::MAX);
        let mut remaining = i64::try_from(limits.max_total_bytes).unwrap_or(i64::MAX);
        let rows =
            self.evidence_rows(RECEIPT_ROWS, params![receipt, g, receipt_a, CANDIDATE_ROWS])?;
        let anchor = match rows.as_slice() {
            [] => return Ok(Err(ReceiptRefusal::Absent)),
            [one] => one,
            _ => return Ok(Err(ReceiptRefusal::Conflict(EvidenceSlot::Receipt))),
        };
        let key = (g, anchor.entity);
        let left = &mut remaining;
        // The literal identifies one entity. That entity must also have only
        // one current receipt, so charge its bytes here with the other slots.
        if let Err(refusal) =
            self.slot(key, Some(receipt_a), EvidenceSlot::Receipt, max_value, left)?
        {
            return Ok(Err(refusal));
        }
        let result = match self.slot(key, result_a, EvidenceSlot::Result, max_value, left)? {
            Ok(row) => row,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let revision = match self.slot(key, revision_a, EvidenceSlot::Revision, max_value, left)? {
            Ok(row) => row,
            Err(refusal) => return Ok(Err(refusal)),
        };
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
        Ok(Ok(ReceiptEvidence {
            head_tx: head,
            entity: self.resolve(anchor.entity)?,
            tx: anchor.tx,
            valid_from: anchor.valid_from.clone(),
            principal,
            result: self.admitted_value(&result)?,
            target_revision: self.admitted_value(&revision)?,
        }))
    }
}

#[cfg(test)]
#[path = "receipt_evidence_tests.rs"]
mod tests;
