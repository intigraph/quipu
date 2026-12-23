//! What a multi-graph search did with its graphs and lexical ranking scans.
//!
//! An HTTP 200 can hide graphs that never answered, and a request can repeat
//! one ranking scan per graph when its readers cannot share it. Every label
//! is fixed; no graph, caller or query text is ever recorded.
use std::cell::Cell;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const OUTCOMES: [&str; 6] = [
    "complete",
    "timeout",
    "capacity",
    "busy",
    "unavailable",
    "error",
];
const SCANS: [&str; 2] = ["independent", "shared"];
const ATTACHMENTS: [&str; 2] = ["refused", "attached"];

#[derive(Default)]
pub(super) struct Registry {
    outcomes: [AtomicU64; OUTCOMES.len()],
    scans: [AtomicU64; SCANS.len()],
    attachments: [AtomicU64; ATTACHMENTS.len()],
}

impl Registry {
    fn outcome(&self, status: &str) {
        let index = OUTCOMES
            .iter()
            .position(|label| *label == status)
            .unwrap_or(OUTCOMES.len() - 1);
        self.outcomes[index].fetch_add(1, Relaxed);
    }

    pub(super) fn render(&self, out: &mut String) {
        family(
            out,
            "quipu_search_graph_outcomes_total",
            "outcome",
            "Planned graphs by final status, for searches that planned two or more.",
            &OUTCOMES,
            &self.outcomes,
        );
        family(
            out,
            "quipu_search_rank_scans_total",
            "kind",
            "Lexical ranking scans started by workers eligible to share one.",
            &SCANS,
            &self.scans,
        );
        family(
            out,
            "quipu_search_rank_attachments_total",
            "result",
            "Eligible graph workers by whether they joined the shared ranking scan.",
            &ATTACHMENTS,
            &self.attachments,
        );
    }
}

fn family(
    out: &mut String,
    name: &str,
    key: &str,
    help: &str,
    labels: &[&str],
    values: &[AtomicU64],
) {
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} counter");
    for (label, value) in labels.iter().zip(values) {
        let _ = writeln!(out, "{name}{{{key}=\"{label}\"}} {}", value.load(Relaxed));
    }
}

fn registry() -> &'static Registry {
    &crate::metrics::metrics().search_shards.1
}

/// Count one planned graph's final status.
pub(crate) fn outcome(status: &str) {
    registry().outcome(status);
}

thread_local! {
    static ELIGIBLE: Cell<bool> = const { Cell::new(false) };
}

/// Marks the current thread as a worker whose ranking scans are counted.
pub(crate) struct Worker(bool);

impl Drop for Worker {
    fn drop(&mut self) {
        ELIGIBLE.set(self.0);
    }
}

/// Record one eligible worker's attachment result and count its scans until
/// the guard drops. Single-graph and historical searches never call this.
#[must_use]
pub(crate) fn worker(attached: bool) -> Worker {
    registry().attachments[usize::from(attached)].fetch_add(1, Relaxed);
    Worker(ELIGIBLE.replace(true))
}

/// Count one started ranking scan, if this thread is an eligible worker.
pub(crate) fn scan(shared: bool) {
    if ELIGIBLE.get() {
        registry().scans[usize::from(shared)].fetch_add(1, Relaxed);
    }
}

/// Outcomes, then `[independent, shared]`, then `[refused, attached]`.
#[cfg(test)]
pub(crate) fn totals() -> ([u64; OUTCOMES.len()], [u64; 2], [u64; 2]) {
    let registry = registry();
    let read = |values: &[AtomicU64; 2]| [0, 1].map(|i| values[i].load(Relaxed));
    (
        std::array::from_fn(|i| registry.outcomes[i].load(Relaxed)),
        read(&registry.scans),
        read(&registry.attachments),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_emits_every_fixed_series_and_nothing_else() {
        let registry = Registry::default();
        registry.outcome("complete");
        registry.outcome("timeout");
        registry.outcome("timeout");
        registry.outcome("urn:not-a-status");
        let mut text = String::new();
        registry.render(&mut text);
        let series: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            series,
            [
                "quipu_search_graph_outcomes_total{outcome=\"complete\"} 1",
                "quipu_search_graph_outcomes_total{outcome=\"timeout\"} 2",
                "quipu_search_graph_outcomes_total{outcome=\"capacity\"} 0",
                "quipu_search_graph_outcomes_total{outcome=\"busy\"} 0",
                "quipu_search_graph_outcomes_total{outcome=\"unavailable\"} 0",
                "quipu_search_graph_outcomes_total{outcome=\"error\"} 1",
                "quipu_search_rank_scans_total{kind=\"independent\"} 0",
                "quipu_search_rank_scans_total{kind=\"shared\"} 0",
                "quipu_search_rank_attachments_total{result=\"refused\"} 0",
                "quipu_search_rank_attachments_total{result=\"attached\"} 0",
            ]
        );
    }

    #[test]
    fn worker_guard_restores_eligibility_after_nesting_and_panic() {
        assert!(!ELIGIBLE.get());
        let outer = worker(true);
        let panic = std::panic::catch_unwind(|| {
            let _inner = worker(false);
            panic!("probe");
        });
        assert!(panic.is_err());
        assert!(ELIGIBLE.get());
        drop(outer);
        assert!(!ELIGIBLE.get());
    }
}
