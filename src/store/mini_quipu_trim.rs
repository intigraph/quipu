//! Trimmed mini schema (docs/design/per-agent-seeds-mini-live.md, rule 2).
//!
//! A mini is materialized from the ACTIVE state of its writable members, so
//! every copied row is current (`op = 1 AND valid_to IS NULL`). On such a
//! file a partial current index over the same columns as a full index holds
//! the same rows in the same order: it is a second copy of that index, built
//! and written for nothing.
//!
//! Only an index that is an exact duplicate AND that no mini query plan needs
//! is left out. `idx_current_gea (g, e, a, v)` duplicates `idx_geav (g, e, a,
//! v)`, and its one forced user (`sparql::count_star`) checks its definition
//! first and falls back to the ordinary plan. The other partial indexes stay:
//! `idx_current_aev`, `idx_current_g` and `idx_active_vge` are forced (or
//! required by presence) by the status pushdown that answers ready queries,
//! by the graph-membership and count paths, and by the mini's member journal
//! (`mini_fork_base.rs`), and `idx_active_vge (v, g, e)` has no full counterpart at all.
//!
//! Local edits after the cut add the mini's own short history, so the file is
//! no longer strictly all-active; entity reads then seek `idx_geav` and skip
//! those few closed rows. That changes a plan's cost, never an answer.

/// Partial current indexes a mini neither builds at materialization nor
/// recreates when it is opened (`Store::migrate_current_entity_index` skips a
/// file carrying the mini marker row).
pub(crate) const DUPLICATE_ON_ACTIVE: &[&str] = &["idx_current_gea"];

#[cfg(test)]
#[path = "mini_quipu_trim_tests.rs"]
mod tests;
