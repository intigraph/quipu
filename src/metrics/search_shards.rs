//! End-to-end HTTP `/search` duration by planned shard count.
//!
//! One observation per legacy `/search` request, at the same point and with the same
//! duration as `quipu_http_request_duration_seconds{endpoint="/search"}`, so
//! the four series plus neighborhood `_count` values sum to that series' `_count`. The label
//! vocabulary is fixed; graph, caller and query identifiers never become labels.
use super::{Hist, Metrics, Mutex};

pub(crate) mod fanout;

/// Fixed `shards` label values, indexed by [`bucket`].
pub const LABELS: [&str; 4] = ["1", "2", "3+", "unknown"];

/// Map a planned shard count onto [`LABELS`].
#[must_use]
pub fn bucket(planned: Option<usize>) -> usize {
    match planned {
        Some(1) => 0,
        Some(2) => 1,
        Some(n) if n >= 3 => 2,
        _ => 3,
    }
}

#[derive(Default)]
pub(super) struct Registry(Mutex<[Hist; LABELS.len()]>, fanout::Registry);

impl Registry {
    pub(super) fn render(&self, out: &mut String) {
        out.push_str(
            "# HELP quipu_search_request_duration_seconds End-to-end HTTP /search duration by planned graph shard count; unknown means refused before planning or not planned.\n\
             # TYPE quipu_search_request_duration_seconds histogram\n",
        );
        let hists = self.0.lock().unwrap();
        for (label, hist) in LABELS.iter().zip(hists.iter()) {
            hist.render(
                out,
                "quipu_search_request_duration_seconds",
                &format!("shards=\"{label}\""),
            );
        }
    }

    pub(super) fn render_fanout(&self, out: &mut String) {
        self.1.render(out);
    }
}

impl Metrics {
    /// Record one terminal `/search` request; call exactly once per request.
    pub fn observe_search_duration(&self, planned: Option<usize>, seconds: f64) {
        self.search_shards.0.lock().unwrap()[bucket(planned)].observe(seconds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shard_counts_map_to_four_fixed_labels() {
        assert_eq!(LABELS[bucket(Some(1))], "1");
        assert_eq!(LABELS[bucket(Some(2))], "2");
        for n in [3, 4, 64, usize::MAX] {
            assert_eq!(LABELS[bucket(Some(n))], "3+");
        }
        for planned in [None, Some(0)] {
            assert_eq!(LABELS[bucket(planned)], "unknown");
        }
    }

    #[test]
    fn render_emits_only_the_bounded_series_and_reconciles_counts() {
        let metrics = Metrics::default();
        for (planned, seconds) in [
            (Some(1), 0.2),
            (Some(2), 4.0),
            (Some(3), 9.0),
            (Some(17), 12.0),
            (None, 0.01),
        ] {
            metrics.observe_search_duration(planned, seconds);
        }
        let mut text = String::new();
        metrics.search_shards.render(&mut text);
        let counts: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("quipu_search_request_duration_seconds_count"))
            .collect();
        assert_eq!(
            counts,
            [
                "quipu_search_request_duration_seconds_count{shards=\"1\"} 1",
                "quipu_search_request_duration_seconds_count{shards=\"2\"} 1",
                "quipu_search_request_duration_seconds_count{shards=\"3+\"} 2",
                "quipu_search_request_duration_seconds_count{shards=\"unknown\"} 1",
            ]
        );
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let labels = &line[line.find('{').unwrap() + 1..line.find('}').unwrap()];
            for pair in labels.split(',') {
                let (key, _) = pair.split_once('=').unwrap();
                assert!(matches!(key, "shards" | "le"), "unexpected label in {line}");
            }
        }
    }
}
