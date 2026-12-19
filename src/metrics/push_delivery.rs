//! Outbound push delivery outcomes.
//!
//! `quipu_push_undelivered_total` is the alerting signal: any increase means a
//! batch exhausted its retries and the receiver never acknowledged it (the
//! range is kept in the `push_deliveries` table as state `undelivered`).
use std::fmt::Write as _;
use std::sync::Mutex;

/// Bounded outcome vocabulary; anything else is not recorded.
const OUTCOMES: [&str; 4] = ["delivered", "failed", "undelivered", "stale"];

#[derive(Default)]
struct State {
    attempts: [u64; OUTCOMES.len()],
    last_undelivered_unix: u64,
}

#[derive(Default)]
pub(super) struct PushDeliveryMetrics {
    state: Mutex<State>,
}

impl PushDeliveryMetrics {
    fn observe(&self, outcome: &str, now_unix: u64) {
        let Some(i) = OUTCOMES.iter().position(|o| *o == outcome) else {
            return;
        };
        let mut s = self.state.lock().unwrap();
        s.attempts[i] += 1;
        if outcome == "undelivered" {
            s.last_undelivered_unix = now_unix;
        }
    }

    pub(super) fn render(&self, out: &mut String) {
        let s = self.state.lock().unwrap();
        out.push_str(
            "# HELP quipu_push_delivery_attempts_total Outbound push attempts by outcome.\n\
             # TYPE quipu_push_delivery_attempts_total counter\n",
        );
        for (o, n) in OUTCOMES.iter().zip(s.attempts) {
            let _ = writeln!(
                out,
                "quipu_push_delivery_attempts_total{{outcome=\"{o}\"}} {n}"
            );
        }
        let _ = write!(
            out,
            "# HELP quipu_push_undelivered_total Push batches that exhausted their retries \
             unacknowledged. Alert on any increase.\n\
             # TYPE quipu_push_undelivered_total counter\n\
             quipu_push_undelivered_total {}\n\
             # HELP quipu_push_last_undelivered_timestamp_seconds Unix time of the most recent \
             undelivered batch (0 = never).\n\
             # TYPE quipu_push_last_undelivered_timestamp_seconds gauge\n\
             quipu_push_last_undelivered_timestamp_seconds {}\n",
            s.attempts[2], s.last_undelivered_unix,
        );
    }
}

impl super::Metrics {
    /// Record one push attempt's outcome: `delivered`, `failed`,
    /// `undelivered` (retries exhausted) or `stale` (state moved in flight).
    pub fn observe_push_delivery(&self, outcome: &str) {
        self.push_delivery
            .observe(outcome, crate::time::epoch_secs());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_series_export_before_any_attempt() {
        let m = PushDeliveryMetrics::default();
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains("quipu_push_delivery_attempts_total{outcome=\"failed\"} 0\n"));
        assert!(out.contains("quipu_push_undelivered_total 0\n"));
    }

    #[test]
    fn undelivered_counts_and_stamps_time() {
        let m = PushDeliveryMetrics::default();
        m.observe("failed", 10);
        m.observe("undelivered", 42);
        m.observe("bogus", 50);
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains("quipu_push_delivery_attempts_total{outcome=\"failed\"} 1\n"));
        assert!(out.contains("quipu_push_undelivered_total 1\n"));
        assert!(out.contains("quipu_push_last_undelivered_timestamp_seconds 42\n"));
    }
}
