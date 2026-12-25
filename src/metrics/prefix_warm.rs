//! How this process's startup replay of the shape history ended.
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// The outcome one server start reports.
#[derive(Clone, Copy, Debug)]
pub enum PrefixWarm {
    /// The bindings were complete, with the listener waiting if it had to.
    Ready,
    /// The wait ran out and the server started while the replay went on.
    Late,
    /// The replay failed; the first compact query retries it.
    Failed,
}

static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Count the one outcome of a server start's prefix replay.
pub fn observe(outcome: PrefixWarm) {
    COUNTS[outcome as usize].fetch_add(1, Ordering::Relaxed);
}

/// Starts counted so far: ready, late, failed.
#[must_use]
pub fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

pub(super) fn render(out: &mut String) {
    out.push_str(
        "# HELP quipu_prefix_warm_total Startup replays of the shape history, by outcome.\n\
         # TYPE quipu_prefix_warm_total counter\n",
    );
    for (outcome, count) in ["ready", "late", "failed"].iter().zip(counts()) {
        let _ = writeln!(
            out,
            "quipu_prefix_warm_total{{outcome=\"{outcome}\"}} {count}"
        );
    }
}
