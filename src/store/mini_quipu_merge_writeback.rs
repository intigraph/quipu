//! Merge commit bookkeeping and current-home shape gates.
use super::{
    LastMerge, MergeBase, MergeReceipt, MiniForkEntry, Result, Store, live_digest_with_budget,
};
use crate::Error;
use rusqlite::params;

/// The design's last paragraph, as a merge base rather than a home cut: a
/// merge that wrote records its head, the base it used (for its remainder)
/// and the digest of the mini-Quipu's live members at that head (the base of
/// the next merge of a new head). The registry's home cut never moves, so
/// home-only changes, held slots and decisions are never folded into a base
/// the mini did not see.
pub(super) fn advance(
    home: &Store,
    mini: &Store,
    entry: &MiniForkEntry,
    receipt: &MergeReceipt,
    base: &MergeBase,
) -> Result<()> {
    // A remainder of the last merge is recorded even when it wrote nothing
    // (every held slot decided to ours): otherwise its held count stays
    // stale and every new head refuses `remainder-pending`. It keeps the
    // digest recorded at that head, which `later_base` already checks.
    let remainder = entry
        .last_merge
        .as_ref()
        .filter(|last| last.incoming == receipt.incoming);
    let wrote = receipt
        .decide_tx
        .iter()
        .chain(&receipt.receive_tx)
        .any(|tx| *tx > 0);
    if !wrote && remainder.is_none() {
        return Ok(());
    }
    let head = incoming_head(&receipt.incoming)?;
    let head_digest = match remainder {
        Some(last) => last.head_digest.clone(),
        None => live_digest_with_budget(mini, head, &entry.writable, entry.base_row_budget)?,
    };
    let mut next = entry.clone();
    next.merged_head = Some(head);
    next.last_merge = Some(LastMerge {
        merge_id: receipt.merge_id.clone(),
        incoming: receipt.incoming.clone(),
        held: receipt.held,
        base: base.clone(),
        head_digest,
    });
    home.conn.execute(
        "UPDATE mini_quipu_forks SET entry = ?1 WHERE name = ?2",
        params![
            serde_json::to_string(&next).map_err(|e| Error::Serialization(e.to_string()))?,
            entry.name
        ],
    )?;
    Ok(())
}

pub(super) fn incoming_head(incoming: &str) -> Result<i64> {
    incoming
        .rsplit_once('#')
        .and_then(|(_, tx)| tx.parse().ok())
        .ok_or_else(|| Error::InvalidValue(format!("mini merge: bad incoming {incoming}")))
}

/// Step 5's gate: the CURRENT home reject-mode shapes over the asserted
/// delta, and the deletion gate over the closes, as fork promote applies.
#[cfg(feature = "shacl")]
pub(super) fn gate(
    home: &Store,
    g: i64,
    plan: &crate::store::forks_merge::ForkMerge,
) -> Result<Option<crate::shacl::ValidationFeedback>> {
    let nt = |facts: &[crate::types::Fact]| -> Result<String> {
        let bytes = crate::rdf::serialize_facts(home, facts, oxrdfio::RdfFormat::NTriples)?;
        String::from_utf8(bytes).map_err(|e| Error::InvalidValue(format!("mini merge: {e}")))
    };
    if !plan.added.is_empty()
        && let Some(shapes) = home.get_combined_shapes()?
    {
        let split = crate::shacl::split_shapes_by_policy(&shapes);
        let feedback = crate::shacl_context::validate_with_store_context(
            home,
            &split.reject,
            &nt(&plan.added)?,
        )?;
        if !feedback.conforms {
            return Ok(Some(feedback));
        }
    }
    if !plan.removed.is_empty() {
        return home.retraction_refusal_nt(&nt(&plan.removed)?, &nt(&plan.added)?, g, true);
    }
    Ok(None)
}
