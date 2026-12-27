//! Evaluate a basic graph pattern as a nested loop over single patterns.
//!
//! `eval_bgp` in `triple.rs` chooses this for the groups that no batched or
//! hash-join plan takes, which includes every group with an expanded type.

use spargebra::term::TriplePattern;

use super::pattern_util::{check_eval_budget, triple_pattern_vars};
use super::triple::eval_triple_pattern_limited;
use super::{Bindings, TemporalContext, nested_order, type_step};
use crate::error::Result;
use crate::store::Store;

/// The rows of `patterns` joined to `seed`, and their variables in source order.
pub(super) fn eval(
    store: &Store,
    patterns: &[TriplePattern],
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<(Vec<Bindings>, Vec<String>)> {
    // The projection header follows source order whatever order runs.
    let mut all_vars = Vec::new();
    for var in patterns.iter().flat_map(triple_pattern_vars) {
        if !all_vars.contains(&var) {
            all_vars.push(var);
        }
    }

    let mut result_rows: Vec<Bindings> = vec![seed.clone()];
    let order = nested_order::plan(store, patterns, ctx, seed)?;
    for (pi, tp) in order.into_iter().map(|i| &patterns[i]).enumerate() {
        // LIMIT pushdown (quipu-0lr): only the pattern that runs LAST may stop
        // early — an earlier pattern's rows are join input, and any of them
        // might survive the remaining patterns. For the last one, every bound row
        // IS a solution, so `row_limit` of them is enough; rusqlite steps the
        // statement lazily, so breaking out genuinely stops the scan instead
        // of discarding a completed one.
        let last = pi + 1 == patterns.len();
        // One type test for all rows, not one for each (see `type_step`).
        if result_rows.len() > 1
            && let Some(rows) =
                type_step::eval(store, tp, &result_rows, ctx, ctx.row_limit.filter(|_| last))?
        {
            result_rows = rows;
            continue;
        }
        let mut new_rows = Vec::new();
        for (i, existing) in result_rows.iter().enumerate() {
            // BGP accumulation multiplies row counts pattern-by-pattern —
            // the SQLite handler interrupts a grinding statement, but the
            // row-count explosion itself is only visible here.
            check_eval_budget(ctx, i, new_rows.len())?;
            if nested_order::literal_subject(tp, existing) {
                continue;
            }
            let remaining = match (last, ctx.row_limit) {
                (true, Some(cap)) => {
                    if new_rows.len() >= cap {
                        break;
                    }
                    Some(cap - new_rows.len())
                }
                _ => None,
            };
            // One seed may produce the entire relation. Bound that scan to
            // one row beyond its remaining budget, then refuse before retaining
            // an oversized relation; never silently truncate a query result.
            let budget = ctx
                .materialization_cap
                .map(|cap| cap.saturating_sub(new_rows.len()).saturating_add(1));
            let limit = match (remaining, budget) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let matches = eval_triple_pattern_limited(store, tp, existing, ctx, limit)?;
            if let Some(cap) = ctx.materialization_cap
                && new_rows.len().saturating_add(matches.len()) > cap
            {
                return Err(crate::Error::QueryComplexity { limit: cap });
            }
            new_rows.extend(matches);
        }
        result_rows = new_rows;
    }

    super::profile::choice("bgp_nested", 1, Some(result_rows.len()));
    Ok((result_rows, all_vars))
}
