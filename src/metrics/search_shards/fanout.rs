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
            "Lexical ranking scans started by searches that can share one.",
            &SCANS,
            &self.scans,
        );
        family(
            out,
            "quipu_search_rank_attachments_total",
            "result",
            "Graph workers in searches that can share a ranking scan, by whether they could.",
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

/// One graph worker of a request that prepared a shared ranking scan.
#[derive(Clone, Copy, Default)]
struct Seat {
    attached: bool,
    counted: bool,
    ranking: bool,
}

thread_local! {
    static SEAT: Cell<Option<Seat>> = const { Cell::new(None) };
}

/// Restores the thread's previous seat when dropped.
pub(crate) struct Worker(Option<Seat>);

impl Drop for Worker {
    fn drop(&mut self) {
        SEAT.set(self.0);
    }
}

/// Remember whether this worker attached. Nothing is counted yet: a request
/// can prepare a shared scan that its workers can never use.
#[must_use]
pub(crate) fn worker(attached: bool) -> Worker {
    Worker(SEAT.replace(Some(Seat {
        attached,
        ..Seat::default()
    })))
}

/// Stops counting this thread's scans when dropped.
pub(crate) struct Ranking;

impl Drop for Ranking {
    fn drop(&mut self) {
        if let Some(seat) = SEAT.get() {
            SEAT.set(Some(Seat {
                ranking: false,
                ..seat
            }));
        }
    }
}

/// Count this worker's attachment once, and its scans until the guard drops.
/// Call only for a ranking that could use the shared scan. Historical and
/// filtered rankings never can, so their own scans say nothing about commits.
#[must_use]
pub(crate) fn ranking() -> Ranking {
    if let Some(seat) = SEAT.get() {
        if !seat.counted {
            registry().attachments[usize::from(seat.attached)].fetch_add(1, Relaxed);
            #[cfg(test)]
            observed::add(1, seat.attached);
        }
        SEAT.set(Some(Seat {
            counted: true,
            ranking: true,
            ..seat
        }));
    }
    Ranking
}

/// Count one started ranking scan, inside a worker's [`ranking`] only.
pub(crate) fn scan(shared: bool) {
    if SEAT.get().is_some_and(|seat| seat.ranking) {
        registry().scans[usize::from(shared)].fetch_add(1, Relaxed);
        #[cfg(test)]
        observed::add(0, shared);
    }
}

/// The same scan and attachment counts for one test's store. The process-wide
/// counters also move with other tests, so they cannot prove a zero.
#[cfg(test)]
pub(crate) mod observed {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    type Counts = [[usize; 2]; 2];
    static STORES: LazyLock<Mutex<HashMap<String, Counts>>> = LazyLock::new(Default::default);
    thread_local! {
        static STORE: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(crate) fn start(path: &str) {
        STORES
            .lock()
            .unwrap()
            .insert(path.to_owned(), Counts::default());
    }

    /// Attribute the current worker thread to the store at `path`.
    pub(crate) fn enter(path: &str) {
        STORE.set(Some(path.to_owned()));
    }

    pub(super) fn add(family: usize, label: bool) {
        STORE.with_borrow(|path| {
            let mut stores = STORES.lock().unwrap();
            if let Some(counts) = path.as_ref().and_then(|path| stores.get_mut(path)) {
                counts[family][usize::from(label)] += 1;
            }
        });
    }

    /// `[independent, shared]`, then `[refused, attached]`.
    pub(crate) fn finish(path: &str) -> Counts {
        STORES.lock().unwrap().remove(path).unwrap()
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
    fn guards_restore_the_seat_after_nesting_and_panic() {
        let ranks = || SEAT.get().map(|seat| [seat.attached, seat.ranking]);
        drop(ranking());
        assert_eq!(ranks(), None, "no seat outside a worker");
        let outer = worker(true);
        let guard = ranking();
        let panic = std::panic::catch_unwind(|| {
            let _inner = worker(false);
            let _guard = ranking();
            assert_eq!(ranks(), Some([false, true]));
            panic!("probe");
        });
        assert!(panic.is_err());
        assert_eq!(ranks(), Some([true, true]));
        drop(guard);
        assert_eq!(ranks(), Some([true, false]));
        drop(outer);
        assert_eq!(ranks(), None);
    }

    #[test]
    fn only_a_ranking_that_can_share_is_counted_and_a_worker_counts_once() {
        observed::start("seat");
        observed::enter("seat");
        let _worker = worker(false);
        scan(false);
        for _ in 0..2 {
            let _ranking = ranking();
            scan(false);
        }
        scan(false);
        assert_eq!(observed::finish("seat"), [[2, 0], [1, 0]]);
    }
}
