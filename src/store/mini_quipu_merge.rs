//! Mini-Quipu slice M3 (docs/design/mini-quipu.md §2.3): merge back IS fork
//! promote (U2). The only difference from a same-store fork is where `theirs`
//! is read: the mini-Quipu file, through a read-only connection. The value
//! rule, the plan and the write are the fork path's own: `Store::fork_merge`
//! over `merge3::merge_slots` and `merge_core::plan_merge` (or `select` for
//! the partial modes of oracle §6), then `receive` and `decide` through the
//! ordinary write gate in ONE savepoint on the home owner. The merge id is
//! `merge_core::merge_id` on the `fork` path.
//!
//! Admission runs in the design's order and every refusal writes nothing:
//! 1 registry open and epochs (`foreign-epoch`); 2 base rebuildable at the
//! cut (`base-unavailable`) and equal to the digest (`base-mismatch`);
//! 3 current home write authority (the owner's fence, then the write gate);
//! 4 one home owner under the current catalog generation (X4); 5 plan, and
//! the write gate under CURRENT home shapes, no exemption; 6 partial modes.
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::{
    GraphSetOwner, LastMerge, MergeBase, MiniForkEntry, Owner, base_digest,
    live_digest_with_budget, member_journal_with_budget,
};
use crate::{
    Error, Result, Store, graph_catalog::GraphSetCatalog, merge_core::selection::Mode,
    merge3::DecisionRecord, store::forks_merge::ForkResolutions,
};

const MERGES: &str = "CREATE TABLE IF NOT EXISTS mini_quipu_merges (
    merge_id   TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    incoming   TEXT NOT NULL,
    decisions  TEXT NOT NULL,
    mode       TEXT NOT NULL,
    resolved   TEXT NOT NULL,
    receipt    TEXT NOT NULL,
    UNIQUE (name, incoming, decisions, mode, resolved)
)";
const SAVEPOINT: &str = "quipu_mini_merge";

#[path = "mini_quipu_receipt.rs"]
pub mod receipt;
use receipt::{RECEIPT_BY_KEY, ReceiptKey};

/// Oracle §6 partial modes; `Atomic` by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MergeMode {
    /// Any held slot holds the whole merge.
    #[default]
    Atomic,
    /// A held slot holds every slot of its entity.
    PartialEntity,
    /// Only the held slot is held.
    PartialSlot,
}

impl MergeMode {
    fn code(self) -> &'static str {
        match self {
            Self::Atomic => "atomic",
            Self::PartialEntity => "partial-entity",
            Self::PartialSlot => "partial-slot",
        }
    }
}

/// A digest of the resolutions themselves, so the R7 key never trusts the
/// caller's decisions hash alone (the fork promote contract keeps that hash).
pub(super) fn resolved_digest(resolutions: Option<&ForkResolutions>) -> String {
    let mut rows: Vec<_> = resolutions
        .into_iter()
        .flatten()
        .map(|(&(e, a), values)| {
            let mut values: Vec<String> = values
                .iter()
                .map(|v| v.to_bytes().iter().map(|b| format!("{b:02x}")).collect())
                .collect();
            values.sort();
            (e, a, values)
        })
        .collect();
    rows.sort();
    crate::share::sha256(serde_json::json!(rows).to_string().as_bytes())
}

impl From<MergeMode> for Mode {
    fn from(m: MergeMode) -> Self {
        match m {
            MergeMode::Atomic => Mode::Atomic,
            MergeMode::PartialEntity => Mode::PartialEntity,
            MergeMode::PartialSlot => Mode::PartialSlot,
        }
    }
}

/// The named admission refusals of this slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeRefusal {
    /// The registry entry is retired or absent.
    RegistryClosed,
    /// The file or the home owner is not the identity and epoch recorded.
    ForeignEpoch,
    /// Home cannot rebuild the base as of the recorded cut.
    BaseUnavailable,
    /// The rebuilt base differs from the recorded digest.
    BaseMismatch,
    /// Writable members moved off the recorded home owner or generation.
    X4MovedOwner,
    /// The last merge still holds slots back. Apply its remainder (the same
    /// incoming) before merging a new head; otherwise the new base would
    /// equal the mini's held values and silently drop the holds. Once the
    /// mini-Quipu has written past that incoming no remainder can be made,
    /// so the way out is a re-fork.
    RemainderPending,
    /// The entry records a merged head but no last merge: it was advanced by
    /// M3 (#1318), whose home cut already folds in home-only changes, held
    /// slots and decisions. Planning on it would land the mini's unchanged
    /// values as one-sided changes, so it refuses; re-fork from current home.
    SecondMerge,
    /// The caller's decisions hash already names different resolutions.
    DecisionsHashReused,
    /// The mini predates declaration bindings or a transaction lacks one.
    DeclarationBindingMissing,
    /// Stored declarations differ from their write-time binding.
    DeclarationBindingMismatch,
}

impl MergeRefusal {
    /// The stable reason code.
    pub fn code(self) -> &'static str {
        match self {
            Self::RegistryClosed => "registry-closed",
            Self::ForeignEpoch => "foreign-epoch",
            Self::BaseUnavailable => "base-unavailable",
            Self::BaseMismatch => "base-mismatch",
            Self::X4MovedOwner => "x4-multi-file",
            Self::RemainderPending => "remainder-pending",
            Self::SecondMerge => "second-merge",
            Self::DecisionsHashReused => "decisions-hash-reused",
            Self::DeclarationBindingMissing => "declaration-binding-missing",
            Self::DeclarationBindingMismatch => "declaration-binding-mismatch",
        }
    }
}

pub(super) fn refused(reason: MergeRefusal, detail: &str) -> Error {
    crate::mini_quipu_refusal::Refusal::Merge(reason).error(format!(
        "mini-Quipu merge refused ({}): {detail}; nothing was written",
        reason.code()
    ))
}

/// One merge-back request. `decided` is the reconcile flow's resolutions
/// (keyed by home term ids), their hash and the reviewer.
pub struct MergeRequest<'a> {
    /// Registry entry name.
    pub name: &'a str,
    /// Partial mode, oracle §6.
    pub mode: MergeMode,
    /// Decided conflicting slots, decisions hash, reviewer.
    pub decided: Option<(&'a ForkResolutions, &'a str, &'a str)>,
    /// The merge instant `Td`.
    pub timestamp: &'a str,
    /// Home applier.
    pub actor: Option<&'a str>,
}

/// What a merge committed, or committed earlier for the same input.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MergeReceipt {
    /// `merge_core::merge_id` on the `fork` path.
    pub merge_id: String,
    /// `store_id@log_epoch#local_tx` of the merged mini-Quipu head.
    pub incoming: String,
    /// Home `receive` transactions, one per member written (`0` for none).
    pub receive_tx: Vec<i64>,
    /// Home `decide` transactions, one per member written (`0` for none).
    pub decide_tx: Vec<i64>,
    /// Slots a partial mode held back.
    pub held: usize,
    /// Per written slot, the mini-Quipu transactions that wrote its incoming
    /// values (slice M4). Absent from a receipt written before M4.
    #[serde(default)]
    pub rows: Vec<MergeRow>,
    /// The carried writer provenance, keyed by mini-Quipu transaction, read
    /// from the file through the fork merge's carriage code (slice M4). It is
    /// data about the origin, never the home transactions' identity. `None`
    /// on a receipt written before M4: unknown, not empty.
    #[serde(default)]
    pub carried: Option<crate::merge_carriage::Carriage>,
}

/// The outcome of a merge back.
#[derive(Debug)]
pub enum MergeBack {
    /// Written through the home write gate in one savepoint.
    Merged(MergeReceipt),
    /// R7: the same input, mode and resolutions were merged before.
    AlreadyApplied(MergeReceipt),
    /// Atomic mode and undecided conflicts. Nothing was written.
    Conflicts(Vec<DecisionRecord>),
    /// The current home shapes refused. Nothing was written.
    #[cfg(feature = "shacl")]
    Refused(crate::shacl::ValidationFeedback),
}

#[path = "mini_quipu_merge_provenance.rs"]
mod provenance;
pub use provenance::MergeRow;
use provenance::carriage;

#[path = "mini_quipu_merge_plan.rs"]
mod plan;
use plan::{later_base, open_theirs, plan_member};
#[path = "mini_quipu_preview.rs"]
mod preview;
pub use preview::{MergePreview, PreviewConflict, preview_cold_on_legacy};
#[path = "mini_quipu_decisions.rs"]
pub mod decisions;
#[path = "mini_quipu_merge_writeback.rs"]
mod writeback;
use writeback::advance;
#[cfg(feature = "shacl")]
use writeback::gate;

/// Step 4: every writable member is still on the recorded home owner and
/// generation (X4).
fn x4(catalog: &GraphSetCatalog, entry: &MiniForkEntry) -> Result<()> {
    let selected: Vec<&str> = entry.writable.iter().map(String::as_str).collect();
    let groups = catalog.plan_read(&selected).map_err(|_| {
        refused(
            MergeRefusal::X4MovedOwner,
            "a writable member left the catalog",
        )
    })?;
    if groups.len() != 1
        || groups[0].owner.store_id != entry.base.store_id
        || groups[0].owner.generation != entry.base.owner_generation
    {
        return Err(refused(
            MergeRefusal::X4MovedOwner,
            "writable members are no longer on the recorded home owner and generation",
        ));
    }
    Ok(())
}

/// Steps 1 and 2, reading only. Returns the mini file.
fn admit(home: &Store, path: &Path, entry: &MiniForkEntry, cold: bool) -> Result<Store> {
    super::refresh::check(home, &entry.name)?;
    let open: Option<String> = home
        .conn
        .query_row(
            "SELECT status FROM mini_quipu_forks WHERE name = ?1",
            [&entry.name],
            |r| r.get(0),
        )
        .optional()?;
    if open.as_deref() != Some("open") {
        return Err(refused(
            MergeRefusal::RegistryClosed,
            "the registry entry is not open",
        ));
    }
    if home.store_id()? != entry.base.store_id || home.log_epoch()? != entry.base.log_epoch {
        return Err(refused(
            MergeRefusal::ForeignEpoch,
            "the home owner is not the identity and epoch of the base cut",
        ));
    }
    let mini = open_theirs(path, entry, cold)?;
    let cut = entry.base.local_tx;
    if cut < 0 || cut > home.latest_tx_id()? {
        return Err(refused(
            MergeRefusal::BaseUnavailable,
            "the base cut is not in home history",
        ));
    }
    let journals = entry
        .writable
        .iter()
        .map(|g| member_journal_with_budget(home, cut, g, entry.base_row_budget))
        .collect::<Result<Vec<_>>>()
        .map_err(|_| {
            refused(
                MergeRefusal::BaseUnavailable,
                "home cannot rebuild the base",
            )
        })?;
    if base_digest(&journals)? != entry.base_digest {
        return Err(refused(
            MergeRefusal::BaseMismatch,
            "the rebuilt base differs from the recorded digest",
        ));
    }
    Ok(mini)
}

fn merge(
    home: &mut Store,
    catalog: &GraphSetCatalog,
    path: &Path,
    req: &MergeRequest<'_>,
    cold: bool,
    portable: Option<&decisions::DecisionFile>,
) -> Result<MergeBack> {
    let entry = super::mini_fork_entry(home, req.name)?
        .ok_or_else(|| refused(MergeRefusal::RegistryClosed, "no such registry entry"))?;
    super::recovery::check(home, req.name)?;
    super::refresh::check(home, req.name)?;
    let mini = admit(home, path, &entry, cold)?;
    let cursor = super::local::StoreCursor {
        store_id: entry.store_id.clone(),
        log_epoch: entry.log_epoch.clone(),
        tx: mini.latest_tx_id()?,
    };
    let key = if let Some(file) = portable {
        decisions::check_request(req, file)?;
        ReceiptKey::with_decisions(&cursor, req, file)?
    } else {
        ReceiptKey::new(&cursor, req)?
    };
    let [name, incoming, decisions, mode, resolved] = key.parts();
    if super::has_table(home, "mini_quipu_merges")?
        && let Some(r) = home
            .conn
            .query_row(
                RECEIPT_BY_KEY,
                params![name, incoming, decisions, mode, resolved],
                |r| r.get::<_, String>(0),
            )
            .optional()?
    {
        let receipt = serde_json::from_str(&r).map_err(|e| Error::Serialization(e.to_string()))?;
        return Ok(MergeBack::AlreadyApplied(receipt));
    }
    let (base, after) = later_base(&mini, &entry, incoming)?;
    let base_id = match &base {
        MergeBase::Home => format!(
            "{}@{}#{}:{}",
            entry.base.store_id, entry.base.log_epoch, entry.base.local_tx, entry.base_digest
        ),
        MergeBase::Mini { head, digest } => {
            format!("{}@{}#{head}:{digest}", entry.store_id, entry.log_epoch)
        }
    };
    // Atomic keeps the fork path's exact id; a partial mode is part of it.
    let keyed = if req.mode == MergeMode::Atomic {
        decisions.to_owned()
    } else {
        format!("{decisions};mode={mode}")
    };
    let merge_id = crate::merge_core::merge_id("fork", incoming, &base_id, &keyed);
    home.ownership_operation(|home| {
        // Step 3: current home write authority. The fence is checked here,
        // and every gate of the write pipeline binds `receive` and `decide`.
        home.ensure_ownership_writable()?;
        // Step 4 after step 3 (design order): one home owner, current generation.
        x4(catalog, &entry)?;
        home.conn.execute_batch(&format!("SAVEPOINT {SAVEPOINT}"))?;
        let key = [incoming, decisions, mode, resolved];
        let at = Later {
            base: &base,
            after: after.as_deref(),
        };
        match write(home, &mini, &entry, req, &merge_id, &at, key, portable) {
            Ok(MergeBack::Merged(r)) => {
                crate::store::release::release(&home.conn, SAVEPOINT)?;
                Ok(MergeBack::Merged(r))
            }
            other => {
                // ownership_operation excludes a caller-owned transaction.
                // RELEASE after ROLLBACK TO can still commit header changes
                // from the registry writer reservation; refusals must not commit.
                home.conn.execute_batch("ROLLBACK")?;
                other
            }
        }
    })
}

/// Steps 5-6 inside the savepoint; anything but `Merged` is rolled back,
/// including the dictionary terms the plan interned.
#[allow(clippy::too_many_arguments)]
fn write(
    home: &mut Store,
    mini: &Store,
    entry: &MiniForkEntry,
    req: &MergeRequest<'_>,
    merge_id: &str,
    at: &Later<'_>,
    [incoming, decisions, mode, resolved]: [&str; 4],
    portable: Option<&decisions::DecisionFile>,
) -> Result<MergeBack> {
    // Reserve the registry writer before checking the recovery fence. The
    // enclosing savepoint rolls this no-op back on every refused merge.
    let open = home.conn.execute(
        "UPDATE mini_quipu_forks SET name=name WHERE name=?1 AND status='open'",
        [req.name],
    )?;
    if open != 1 {
        return Err(refused(
            MergeRefusal::RegistryClosed,
            "registration closed before merge",
        ));
    }
    super::recovery::check(home, req.name)?;
    super::refresh::check(home, req.name)?;
    if super::mini_fork_entry(home, req.name)?.as_ref() != Some(entry) {
        return Err(refused(
            MergeRefusal::RegistryClosed,
            "registration changed before merge",
        ));
    }
    if let Some(file) = portable {
        file.validate_plan(&preview::build(home, mini, entry, req)?)?;
    }
    let cut = entry.base.local_tx;
    let mut plans = Vec::new();
    for graph in &entry.writable {
        let portable_resolutions = portable
            .map(|file| file.resolutions(home, mini, graph))
            .transpose()?;
        let (g, mg, plan) = plan_member(
            home,
            mini,
            graph,
            (at.base, cut),
            portable_resolutions.as_ref().or(req.decided.map(|d| d.0)),
            req.mode.into(),
            Some(req.timestamp),
        )?;
        plans.push((g, mg, graph.clone(), plan));
    }
    if let Some((resolved, _, _)) = req.decided
        && resolved.keys().any(|key| {
            !plans
                .iter()
                .any(|(_, _, _, p)| p.resolution_slots.contains(key))
        })
    {
        return Err(crate::mini_quipu_refusal::Refusal::InvalidDecision.error(
            "fork merge: a decision names a slot that is not in conflict; nothing was written",
        ));
    }
    if req.mode == MergeMode::Atomic {
        let conflicts: Vec<_> = plans
            .iter()
            .flat_map(|(_, _, _, p)| p.conflicts.clone())
            .collect();
        if !conflicts.is_empty() {
            return Ok(MergeBack::Conflicts(conflicts));
        }
    }
    #[cfg(feature = "shacl")]
    for (_g, _, _, plan) in &plans {
        if let Some(feedback) = gate(home, *_g, plan)? {
            return Ok(MergeBack::Refused(feedback));
        }
    }
    let (rows, carried) = carriage(home, mini, &plans)?;
    let carried_digest = crate::share::sha256(
        serde_json::to_string(&carried)
            .map_err(|e| Error::Serialization(e.to_string()))?
            .as_bytes(),
    );
    let mut source = format!(
        "mini-quipu-merge:{};merge={merge_id};incoming={incoming}",
        req.name
    );
    if let Some((_, sha, reviewer)) = req.decided {
        source.push_str(&format!(";decisions={sha};reviewer={reviewer}"));
    }
    if let Some(file) = portable {
        source.push_str(&format!(
            ";decisions={decisions};reviewer={}",
            file.reviewer
        ));
    }
    // Oracle §6 sequencing: a later merge or a remainder names the earlier.
    if let Some(earlier) = at.after {
        source.push_str(&format!(";after={earlier}"));
    }
    // Slice M4: the carried provenance by digest; the object is in the entry.
    source.push_str(&format!(";carried={carried_digest}"));
    let mut receipt = MergeReceipt {
        merge_id: merge_id.to_owned(),
        incoming: incoming.to_owned(),
        receive_tx: Vec::new(),
        decide_tx: Vec::new(),
        held: plans.iter().map(|(_, _, _, p)| p.held).sum(),
        rows,
        carried: Some(carried),
    };
    for (step, decide) in [("receive", false), ("decide", true)] {
        for (g, _, _, plan) in &plans {
            let datums = if decide { &plan.decide } else { &plan.receive };
            #[cfg(not(target_arch = "wasm32"))]
            crate::merge_plan_gate::datums(home, &[datums], None)?;
            let tx = if datums.is_empty() {
                0
            } else {
                let src = format!("{source};step={step}");
                home.transact_to_graph(datums, req.timestamp, req.actor, Some(&src), *g)?
            };
            if decide {
                &mut receipt.decide_tx
            } else {
                &mut receipt.receive_tx
            }
            .push(tx);
        }
    }
    advance(home, mini, entry, &receipt, at.base)?;
    home.conn.execute_batch(MERGES)?;
    let taken: Option<String> = home
        .conn
        .query_row(
            "SELECT resolved FROM mini_quipu_merges WHERE merge_id = ?1",
            [merge_id],
            |r| r.get(0),
        )
        .optional()?;
    if taken.is_some_and(|other| other != resolved) {
        return Err(refused(
            MergeRefusal::DecisionsHashReused,
            "this decisions hash already named different resolutions",
        ));
    }
    home.conn.execute(
        "INSERT INTO mini_quipu_merges (merge_id, name, incoming, decisions, mode, resolved, \
         receipt) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            merge_id,
            req.name,
            incoming,
            decisions,
            mode,
            resolved,
            serde_json::to_string(&receipt).map_err(|e| Error::Serialization(e.to_string()))?
        ],
    )?;
    Ok(MergeBack::Merged(receipt))
}

/// Where a merge plans from, and which earlier merge it names.
struct Later<'a> {
    base: &'a MergeBase,
    after: Option<&'a str>,
}

#[path = "mini_quipu_merge_reader.rs"]
mod reader;
pub use reader::{merge_cold_on_legacy, merge_cold_with_decisions_on_legacy, merge_on_legacy};

#[cfg(test)]
#[path = "mini_quipu_merge_tests.rs"]
mod tests;
