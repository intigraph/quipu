//! Stop a `GROUP BY` over `GRAPH ?g` that cannot finish within its deadline.
//!
//! An aggregate has no answer until every graph has been read, so a caller used
//! to wait for the whole deadline to learn that there was none. The loop over
//! graphs shows its own rate much earlier. Once a sample spread across the
//! candidates has been read, and even the CHEAPEST graph so far, repeated for
//! every graph still to come, would overrun the time left, the query is refused.
//!
//! The cheapest cost is used on purpose: one empty or small graph in the sample
//! makes the estimate tiny, so a store with a few large graphs and many small
//! ones keeps running. The refusal is an error, never a partial aggregate.
use std::time::Duration;

use crate::sparql::{Bindings, TemporalContext};
use crate::time::Deadline;
use crate::{Error, Result};

/// Graphs read before the first estimate. Fewer candidates are never refused.
pub(super) const SAMPLE: usize = 16;

pub(super) struct Pace {
    deadline: Deadline,
    total: usize,
    done: usize,
    cheapest: Duration,
    left: Duration,
}

impl Pace {
    /// `None` when the loop does not feed a `GROUP BY`, has no deadline, may
    /// stop early at a row limit, or ranges too few graphs to estimate.
    pub(super) fn start(ctx: &TemporalContext, total: usize) -> Option<Self> {
        if !ctx.grouped || ctx.row_limit.is_some() || total <= SAMPLE {
            return None;
        }
        let deadline = ctx.deadline?;
        Some(Self {
            deadline,
            total,
            done: 0,
            cheapest: Duration::MAX,
            left: deadline.remaining_duration(),
        })
    }

    /// Record one finished graph.
    ///
    /// # Errors
    /// [`Error::GroupByOverBudget`] when the remaining graphs cannot be read
    /// before the deadline.
    pub(super) fn finished_graph(&mut self) -> Result<()> {
        let left = self.deadline.remaining_duration();
        self.cheapest = self.cheapest.min(self.left.saturating_sub(left));
        self.left = left;
        self.done += 1;
        if !cannot_finish(self.done, self.total, self.cheapest, left) {
            return Ok(());
        }
        let limit = Duration::from_millis(self.deadline.budget_millis());
        Err(Error::GroupByOverBudget {
            graphs_read: self.done,
            graphs: self.total,
            elapsed_ms: limit.saturating_sub(left).as_millis(),
            limit_ms: limit.as_millis(),
        })
    }
}

fn cannot_finish(done: usize, total: usize, cheapest: Duration, left: Duration) -> bool {
    let remaining = u32::try_from(total.saturating_sub(done)).unwrap_or(u32::MAX);
    done >= SAMPLE && cheapest.saturating_mul(remaining) > left
}

/// Visit order: [`SAMPLE`] positions spread over the registry, then the rest.
/// Graphs created together tend to be alike, so a prefix is a poor sample.
pub(super) fn order(total: usize, paced: bool) -> Vec<usize> {
    if !paced {
        return (0..total).collect();
    }
    let mut order: Vec<usize> = (0..SAMPLE).map(|i| i * total / SAMPLE).collect();
    let sampled: std::collections::HashSet<usize> = order.iter().copied().collect();
    order.extend((0..total).filter(|i| !sampled.contains(i)));
    order
}

/// The rows of every graph, in registry order whatever order they were read in.
pub(super) fn in_registry_order(
    found: Vec<(Vec<Bindings>, Vec<String>)>,
) -> (Vec<Bindings>, Vec<String>) {
    let mut rows = Vec::with_capacity(found.iter().map(|(rows, _)| rows.len()).sum());
    let mut vars = Vec::new();
    for (mut graph_rows, graph_vars) in found {
        rows.append(&mut graph_rows);
        for var in graph_vars {
            if !vars.contains(&var) {
                vars.push(var);
            }
        }
    }
    (rows, vars)
}

#[cfg(test)]
#[path = "graph_pace_tests.rs"]
mod tests;
