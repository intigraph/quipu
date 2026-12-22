//! Separate HTTP accounting for the strict planner. Expanded is reserved.
use super::{ACTIVE, Hist, Mutex, Stopwatch};
use crate::metrics::Metrics;

const LABELS: [&str; 6] = [
    "scope_resolution",
    "seed_discovery",
    "walk",
    "scoped_ranking",
    "evidence_admission",
    "serialization",
];

#[derive(Default)]
pub(in crate::metrics) struct Registry {
    phases: Mutex<[Hist; 6]>,
    duration: Mutex<Hist>,
}

impl Registry {
    pub(in crate::metrics) fn render(&self, out: &mut String) {
        out.push_str("# TYPE quipu_neighborhood_phase_seconds histogram\n");
        for (label, hist) in LABELS.iter().zip(self.phases.lock().unwrap().iter()) {
            hist.render(
                out,
                "quipu_neighborhood_phase_seconds",
                &format!("scope=\"strict\",phase=\"{label}\""),
            );
        }
        out.push_str("# TYPE quipu_neighborhood_request_duration_seconds histogram\n");
        self.duration.lock().unwrap().render(
            out,
            "quipu_neighborhood_request_duration_seconds",
            "scope=\"strict\"",
        );
    }
}

impl Metrics {
    /// Split the same terminal duration recorded by the endpoint histogram.
    pub fn observe_neighborhood_duration(&self, seconds: f64) {
        self.search_phases
            .neighborhood
            .duration
            .lock()
            .unwrap()
            .observe(seconds);
    }
}

/// Fixed phase vocabulary for the strict planner.
#[derive(Clone, Copy)]
#[allow(missing_docs)]
pub enum Phase {
    ScopeResolution,
    SeedDiscovery,
    Walk,
    ScopedRanking,
    EvidenceAdmission,
    Serialization,
}

/// Measures one complete phase, including early returns.
pub struct Timer(Phase, Stopwatch, std::sync::Arc<super::Registry>);

impl Drop for Timer {
    fn drop(&mut self) {
        let seconds = self.1.elapsed().as_secs_f64();
        self.2.neighborhood.phases.lock().unwrap()[self.0 as usize].observe(seconds);
    }
}

/// Time one planner phase inside an HTTP search scope.
#[must_use]
pub fn phase(phase: Phase) -> Option<Timer> {
    ACTIVE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|a| Timer(phase, Stopwatch::start(), a.registry.clone()))
    })
}
