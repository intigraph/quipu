//! Keyword work started by one HTTP search, sampled at request completion.
//! Independent ranking still uses FTS. Only the literal scan bypasses it.
use super::{ACTIVE, Arc, Call, Ordering};

pub(crate) enum Path {
    Shared = 1,
    Independent = 2,
    Literal = 4,
}

// Index by the union of observed paths. A timeout may precede any scan.
const LABELS: [&str; 8] = [
    "unobserved",
    "fts_shared",
    "fts_independent",
    "fts_shared+fts_independent",
    "literal_scan",
    "fts_shared+literal_scan",
    "fts_independent+literal_scan",
    "fts_shared+fts_independent+literal_scan",
];

pub(crate) fn current() -> Option<Arc<Call>> {
    ACTIVE.with(|slot| slot.borrow().as_ref().map(|(call, _)| call.clone()))
}

impl Call {
    pub(crate) fn record_keyword_path(&self, path: Path) {
        self.keyword_paths.fetch_or(path as u8, Ordering::Relaxed);
    }

    /// Fixed description of paths started so far, including partial searches.
    pub fn keyword_path(&self) -> &'static str {
        LABELS[usize::from(self.keyword_paths.load(Ordering::Relaxed))]
    }

    /// Accept only known path combinations from the selected private worker.
    pub fn receive_keyword_path(&self, label: &str) {
        if let Some(mask) = LABELS.iter().position(|&s| s == label) {
            self.keyword_paths.fetch_or(mask as u8, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search_outcome::{Operation, observation::Surface};

    #[test]
    fn paths_accumulate_across_workers_and_only_known_values_cross_the_proxy() {
        let call = Call::new(Surface::Http, Operation::Search);
        let primary = Call::new(Surface::Http, Operation::Search);
        std::thread::scope(|scope| {
            for path in [Path::Independent, Path::Shared, Path::Independent] {
                scope.spawn(|| call.record_keyword_path(path));
            }
        });
        assert_eq!(call.keyword_path(), "fts_shared+fts_independent");
        primary.receive_keyword_path("query text");
        assert_eq!(primary.keyword_path(), "unobserved");
        primary.receive_keyword_path(call.keyword_path());
        assert_eq!(primary.keyword_path(), call.keyword_path());
        call.record_keyword_path(Path::Literal);
        assert_eq!(
            call.keyword_path(),
            "fts_shared+fts_independent+literal_scan"
        );
        assert_eq!(primary.keyword_path(), "fts_shared+fts_independent");
    }
}
