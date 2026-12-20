//! Relay lag: how long a newly visible relay watermark took to arrive.
//!
//! Each time a read observes a relay coverage cursor beyond the last one this
//! endpoint saw, the sample is the observation time minus the watermark's
//! source time. An unproved source time records nothing. The window is
//! bounded, so the p95 describes recent arrivals.
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;

/// The number of recent samples the p95 is computed over.
const WINDOW: usize = 4096;

#[derive(Debug, Default)]
struct Window {
    last_cursor: Option<i64>,
    samples: VecDeque<u64>,
}

/// A bounded window of relay lag samples, in milliseconds.
#[derive(Debug, Default)]
pub(crate) struct RelayLag {
    window: Mutex<Window>,
}

/// A snapshot of the relay lag metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayLagMetric {
    /// The nearest-rank 95th percentile, or `None` with no samples.
    pub p95_ms: Option<u64>,
    /// How many samples the percentile covers.
    pub samples: usize,
}

impl RelayLag {
    /// Record a newly observed watermark at `now`.
    pub(crate) fn observe(&self, cursor: Option<i64>, source_time: Option<&str>, now: SystemTime) {
        let (Some(cursor), Some(time)) = (cursor, source_time) else {
            return;
        };
        let Some(source) = crate::time::epoch_of_rfc3339(time) else {
            return;
        };
        let Ok(now) = now.duration_since(UNIX_EPOCH) else {
            return;
        };
        let source_ms = i128::from(source) * 1000;
        let lag = (i128::try_from(now.as_millis()).unwrap_or(i128::MAX) - source_ms).max(0);
        let mut window = self.window.lock();
        if window.last_cursor.is_some_and(|last| cursor <= last) {
            return;
        }
        window.last_cursor = Some(cursor);
        if window.samples.len() == WINDOW {
            window.samples.pop_front();
        }
        window
            .samples
            .push_back(u64::try_from(lag).unwrap_or(u64::MAX));
    }

    /// The current metric.
    pub(crate) fn metric(&self) -> RelayLagMetric {
        let window = self.window.lock();
        let mut sorted: Vec<u64> = window.samples.iter().copied().collect();
        sorted.sort_unstable();
        let p95_ms = (!sorted.is_empty()).then(|| {
            let rank = (sorted.len() * 95).div_ceil(100).max(1);
            sorted[rank - 1]
        });
        RelayLagMetric {
            p95_ms,
            samples: sorted.len(),
        }
    }
}

impl super::LocalEndpoint {
    /// The relay lag p95 over recently observed watermarks.
    #[must_use]
    pub fn relay_lag(&self) -> RelayLagMetric {
        self.lag.metric()
    }

    /// The endpoint metrics in Prometheus text exposition format.
    #[must_use]
    pub fn metrics_text(&self) -> String {
        let metric = self.relay_lag();
        let mut text = String::from(
            "# HELP quipu_local_relay_lag_p95_ms Relay watermark arrival lag p95.\n\
             # TYPE quipu_local_relay_lag_p95_ms gauge\n",
        );
        if let Some(p95) = metric.p95_ms {
            text.push_str(&format!("quipu_local_relay_lag_p95_ms {p95}\n"));
        }
        text.push_str(&format!(
            "# TYPE quipu_local_relay_lag_samples gauge\nquipu_local_relay_lag_samples {}\n",
            metric.samples
        ));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn samples_only_new_watermarks_and_reports_nearest_rank_p95() {
        let lag = RelayLag::default();
        let at = |s: u64| UNIX_EPOCH + Duration::from_millis(s);
        assert_eq!(lag.metric().p95_ms, None);
        lag.observe(Some(1), Some("1970-01-01T00:00:01Z"), at(1_250));
        lag.observe(Some(1), Some("1970-01-01T00:00:01Z"), at(9_000));
        lag.observe(Some(0), Some("1970-01-01T00:00:00Z"), at(9_000));
        lag.observe(Some(2), None, at(9_000));
        assert_eq!(lag.metric().samples, 1);
        for i in 0..99 {
            lag.observe(Some(10 + i), Some("1970-01-01T00:00:01Z"), at(1_100));
        }
        lag.observe(Some(500), Some("1970-01-01T00:00:01Z"), at(60_000));
        let metric = lag.metric();
        assert_eq!(metric.samples, 101);
        assert_eq!(metric.p95_ms, Some(100));
    }
}
