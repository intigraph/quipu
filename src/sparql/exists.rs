//! ASK evaluation: answer existence without materialising every solution.
//!
//! Split from `pattern.rs` to keep that file under the 500-line ceiling, and
//! because "does a solution exist" is a different question from "what are the
//! solutions" — the whole point of aegis-yzn4vp is that answering the first by
//! computing the second cost 4.36 s where 4.2 ms would do.

use spargebra::algebra::GraphPattern;

use super::limited_scan;
use super::pattern::{eval_pattern, limit_pushdown_safe};
use super::{Bindings, TemporalContext};
use crate::Result;
use crate::Store;

/// Answer ASK without materialising every solution (aegis-yzn4vp).
///
/// `ASK` asks whether AT LEAST ONE solution exists, so it may stop at the first
/// row. It did not: the arm evaluated the whole pattern and then tested
/// `!rows.is_empty()`, which on the deployed 5.7 GB store made
/// `ASK { ?s ?p ?o }` take **4.36 s** (6.65 s measured on the server host) while
/// the equivalent `SELECT ?s WHERE { ?s ?p ?o } LIMIT 1` took **4.2 ms** — the
/// control proving the engine could already stop at the first row on the
/// identical pattern.
///
/// That was not merely slow. The obvious liveness probe for this store is an
/// unbounded `ASK`, so the cheapest question anyone asks was the most expensive
/// one to answer, and it consumed 4.4 s of a 10 s health-check budget while the
/// store was completely idle.
///
/// The limit is pushed under the same `limit_pushdown_safe` gate the SELECT path
/// uses, plus GRAPH over one triple pattern (see `single_pattern`). Anything
/// else (FILTER, MINUS, ORDER BY, ...) falls back to full evaluation and is
/// unchanged.
///
/// The cap alone does not stop SQLite: the leaf's `GROUP BY` can read the whole
/// graph before it yields a row. A single-pattern leaf is therefore also read
/// lazily; duplicate physical rows cannot change whether a row exists.
pub fn eval_pattern_exists(
    store: &Store,
    pattern: &GraphPattern,
    ctx: &TemporalContext,
) -> Result<bool> {
    let Some(cap) = exists_row_limit(pattern, ctx) else {
        return Ok(!eval_pattern(store, pattern, ctx)?.0.is_empty());
    };
    let capped = TemporalContext {
        row_limit: Some(cap),
        ..ctx.clone()
    };
    let lazy = single_pattern(pattern) && limited_scan::current(ctx, &Bindings::default());
    let (rows, _) = limited_scan::scoped(lazy, || eval_pattern(store, pattern, &capped))?;
    Ok(!rows.is_empty())
}

/// The row cap `ASK` may evaluate under, or `None` to evaluate in full.
///
/// Split out so the SHORT-CIRCUIT ITSELF is assertable. A test that only checks
/// the boolean answer passes whether or not the cap is applied — it would be a
/// test of correctness wearing the name of a test of cost, which is the shape
/// this codebase keeps getting caught by. Asserting this function pins the
/// mechanism: remove the cap and it returns `None`, and the test fails.
pub(crate) fn exists_row_limit(pattern: &GraphPattern, ctx: &TemporalContext) -> Option<usize> {
    if !limit_pushdown_safe(pattern) && !single_pattern(pattern) {
        return None;
    }
    Some(ctx.row_limit.map_or(1, |existing| existing.min(1)))
}

/// One triple pattern, optionally inside GRAPH: its first row settles the ASK.
///
/// GRAPH only re-scopes its inner pattern, so one inner solution is one outer
/// solution. That holds for `GRAPH ?g` too: each graph is evaluated with `?g`
/// already bound, so its rows agree on `?g` and are all kept or all dropped.
///
/// Several patterns inside GRAPH would also answer correctly under the cap, but
/// the named-graph star planners (`sql_star`, `batch_star`) refuse a capped
/// scan. Capping those joins would trade a batched plan for one lookup per row.
fn single_pattern(pattern: &GraphPattern) -> bool {
    match pattern {
        GraphPattern::Graph { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Reduced { inner } => single_pattern(inner),
        GraphPattern::Bgp { patterns } => patterns.len() == 1,
        _ => false,
    }
}

#[cfg(test)]
#[path = "exists_tests.rs"]
mod tests;
