//! Planned shard count for one logical call, read once by its transport.
//!
//! The count is the number of graph shards a parallel search planned before
//! any of them ran, so partial, refused-after-planning and timed-out requests
//! keep it. Requests refused before planning, and execution paths that never
//! plan shards, leave it unknown.
use std::sync::atomic::Ordering;

use super::{ACTIVE, Call};

impl Call {
    /// Planned shard count, or `None` when no plan was recorded.
    #[must_use]
    pub fn planned_shards(&self) -> Option<usize> {
        match self.planned_shards.load(Ordering::Acquire) {
            0 => None,
            n => Some(n),
        }
    }
}

/// Record the active call's shard plan. The first plan wins, so a nested
/// search cannot relabel the outer request. Without an active call, or with
/// an empty plan, nothing is recorded and the count stays unknown.
pub fn record_planned_shards(count: usize) {
    if count == 0 {
        return;
    }
    ACTIVE.with(|slot| {
        if let Some((call, _)) = slot.borrow().as_ref() {
            let _ =
                call.planned_shards
                    .compare_exchange(0, count, Ordering::AcqRel, Ordering::Acquire);
        }
    });
}

impl Call {
    /// True after the strict request passes the feature and parameter guards.
    pub fn is_neighborhood(&self) -> bool {
        self.neighborhood.load(Ordering::Acquire)
    }
}

/// Carry the planner choice through blocking work to terminal HTTP accounting.
pub fn record_neighborhood() {
    ACTIVE.with(|slot| {
        if let Some((call, _)) = slot.borrow().as_ref() {
            call.neighborhood.store(true, Ordering::Release);
        }
    });
}
