//! Bounded, process-local counters for committed automatic SQLite embeddings.
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(crate) struct Counts {
    pub first: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub unknown: u64,
}

#[derive(Default)]
pub(super) struct Counters {
    first: AtomicU64,
    changed: AtomicU64,
    unchanged: AtomicU64,
    unknown: AtomicU64,
}

impl Counters {
    fn add(&self, counts: &Counts) {
        self.first.fetch_add(counts.first, Ordering::Relaxed);
        self.changed.fetch_add(counts.changed, Ordering::Relaxed);
        self.unchanged
            .fetch_add(counts.unchanged, Ordering::Relaxed);
        self.unknown.fetch_add(counts.unknown, Ordering::Relaxed);
    }

    pub(super) fn render(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "# HELP quipu_vector_first_inserts_total Committed automatic SQLite vector inserts without a retained predecessor.\n\
             # TYPE quipu_vector_first_inserts_total counter\n\
             quipu_vector_first_inserts_total {}\n\
             # HELP quipu_vector_replacements_total Committed automatic SQLite vector replacements by input text comparison.\n\
             # TYPE quipu_vector_replacements_total counter",
            self.first.load(Ordering::Relaxed)
        );
        for (input, count) in [
            ("changed", &self.changed),
            ("unchanged", &self.unchanged),
            ("unknown", &self.unknown),
        ] {
            let _ = writeln!(
                out,
                "quipu_vector_replacements_total{{input=\"{input}\"}} {}",
                count.load(Ordering::Relaxed)
            );
        }
    }
}

pub(crate) fn record(counts: &Counts) {
    super::metrics().vector_writes.add(counts);
    #[cfg(test)]
    LOCAL.with(|m| m.vector_writes.add(counts));
}

// Isolate delta assertions from other concurrently running store tests.
#[cfg(test)]
thread_local! {
    pub(crate) static LOCAL: super::Metrics = super::Metrics::default();
}
