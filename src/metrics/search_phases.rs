//! Request phase totals for HTTP `/search`, including work on shard threads.
pub mod neighborhood;
use std::cell::RefCell;
use std::sync::Arc;

use super::{Hist, Mutex};
use crate::time::Stopwatch;

/// Fixed phase vocabulary; caller input cannot create labels.
#[derive(Clone, Copy)]
pub enum Phase {
    /// Query embedding provider work.
    Embedding,
    /// Vector retrieval, including candidate filtering and metadata loading.
    Vector,
    /// Full-text retrieval, including lexical candidate filtering.
    Keyword,
    /// Deduplication, content ranking and fusion.
    Ranking,
    /// Graph reads and response construction for surviving hits.
    Hydration,
    /// Encoding the final HTTP JSON body.
    Serialization,
}

const LABELS: [&str; 6] = [
    "embedding",
    "vector",
    "keyword",
    "ranking",
    "hydration",
    "serialization",
];

#[derive(Default)]
pub(super) struct Registry {
    legacy: Mutex<[Hist; LABELS.len()]>,
    pub(super) neighborhood: neighborhood::Registry,
}

impl Registry {
    pub(super) fn render(&self, out: &mut String) {
        out.push_str(
            "# HELP quipu_search_phase_seconds Accumulated phase work seconds per HTTP search; parallel shard work is summed.\n\
             # TYPE quipu_search_phase_seconds histogram\n",
        );
        for (label, hist) in LABELS.iter().zip(self.legacy.lock().unwrap().iter()) {
            hist.render(
                out,
                "quipu_search_phase_seconds",
                &format!("phase=\"{label}\""),
            );
        }
    }
}

struct Accounting {
    call: Option<Arc<crate::search_outcome::observation::Call>>,
    registry: Arc<Registry>,
    seconds: Mutex<[Option<f64>; LABELS.len()]>,
}

impl Accounting {
    fn add(&self, phase: Phase, seconds: f64) {
        let mut totals = self.seconds.lock().unwrap();
        *totals[phase as usize].get_or_insert(0.0) += seconds;
    }
}

impl Drop for Accounting {
    fn drop(&mut self) {
        let mut histograms = self.registry.legacy.lock().unwrap();
        for (hist, seconds) in histograms.iter_mut().zip(*self.seconds.lock().unwrap()) {
            if let Some(seconds) = seconds {
                hist.observe(seconds);
            }
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Arc<Accounting>>> = const { RefCell::new(None) };
}

/// Captured on the coordinator and installed on shard workers, even without explain.
#[derive(Clone)]
pub(crate) struct Context(Option<Arc<Accounting>>);

struct Scope(Option<Arc<Accounting>>);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|active| *active.borrow_mut() = self.0.take());
    }
}

impl Context {
    pub(crate) fn capture() -> Self {
        Self(ACTIVE.with(|active| active.borrow().clone()))
    }

    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let _scope = Scope(ACTIVE.with(|active| active.replace(self.0.clone())));
        work()
    }
}

/// Establish accounting only for `/search`; restore it on success, error or panic.
pub fn run<T>(enabled: bool, work: impl FnOnce() -> T) -> T {
    Context(enabled.then(|| {
        Arc::new(Accounting {
            call: crate::search_outcome::observation::keyword::current(),
            registry: super::metrics().search_phases.clone(),
            seconds: Mutex::new([None; LABELS.len()]),
        })
    }))
    .run(work)
}

// The same accounting context follows workers even without explain.
pub(crate) fn keyword_path(path: crate::search_outcome::observation::keyword::Path) {
    ACTIVE.with(|active| {
        if let Some(call) = active.borrow().as_ref().and_then(|a| a.call.as_ref()) {
            call.record_keyword_path(path);
        }
    });
}

/// RAII timer that also accounts for early returns and errors.
pub struct Timer {
    accounting: Arc<Accounting>,
    phase: Phase,
    start: Stopwatch,
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.accounting
            .add(self.phase, self.start.elapsed().as_secs_f64());
    }
}

/// Library/CLI calls outside HTTP search accounting acquire no clock.
#[must_use]
pub fn phase(phase: Phase) -> Option<Timer> {
    ACTIVE.with(|active| {
        active.borrow().as_ref().map(|accounting| Timer {
            accounting: accounting.clone(),
            phase,
            start: Stopwatch::start(),
        })
    })
}

#[cfg(test)]
pub(crate) fn sample_ms() -> [f64; LABELS.len()] {
    let accounting = Context::capture().0.unwrap();
    accounting
        .seconds
        .lock()
        .unwrap()
        .map(|s| s.unwrap_or_default() * 1000.0)
}

#[cfg(test)]
mod tests;
