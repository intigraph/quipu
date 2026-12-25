//! Search indexes that the configuration asks for and an enrolled file lacks.
//!
//! An enrolled file refuses schema changes, so startup cannot create the index
//! and serves without it. The warning is printed once; this gauge stays, so an
//! alert does not depend on reading the log.
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// A derived index that startup installs in an ordinary file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupIndex {
    /// `[quipu.search] compact_vectors`
    CompactVectors,
    /// `[quipu.search] keyword`
    Keyword,
}

impl StartupIndex {
    /// The `[quipu.search]` key, also the metric label.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::CompactVectors => "compact_vectors",
            Self::Keyword => "keyword",
        }
    }
}

/// Process-wide, like the startup that fills it.
static MISSING: MissingIndexes = MissingIndexes {
    compact_vectors: AtomicU64::new(0),
    keyword: AtomicU64::new(0),
};

#[derive(Default)]
struct MissingIndexes {
    compact_vectors: AtomicU64,
    keyword: AtomicU64,
}

impl MissingIndexes {
    fn count(&self, index: StartupIndex) -> &AtomicU64 {
        match index {
            StartupIndex::CompactVectors => &self.compact_vectors,
            StartupIndex::Keyword => &self.keyword,
        }
    }

    /// Always exported: zero says that every configured index is there.
    fn render(&self, out: &mut String) {
        out.push_str(
            "# HELP quipu_search_index_missing_files Enrolled files served without a search index that the configuration asks for.\n\
             # TYPE quipu_search_index_missing_files gauge\n",
        );
        for index in [StartupIndex::CompactVectors, StartupIndex::Keyword] {
            let _ = writeln!(
                out,
                "quipu_search_index_missing_files{{index=\"{}\"}} {}",
                index.key(),
                self.count(index).load(Ordering::Relaxed),
            );
        }
    }
}

/// Record one file that startup serves without `index`.
pub fn observe_missing(index: StartupIndex) {
    MISSING.count(index).fetch_add(1, Ordering::Relaxed);
}

pub(super) fn render(out: &mut String) {
    MISSING.render(out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_zero_and_counts_each_index_alone() {
        let m = MissingIndexes::default();
        m.count(StartupIndex::CompactVectors)
            .fetch_add(2, Ordering::Relaxed);
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains("quipu_search_index_missing_files{index=\"compact_vectors\"} 2\n"));
        assert!(out.contains("quipu_search_index_missing_files{index=\"keyword\"} 0\n"));
    }
}
