//! Reclaim idle HTTP caller slots without losing accumulated observations.
use super::{MAX_CLIENTS, Metrics, outcomes, request_key};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(30 * 60);
const LOG_WINDOW: Duration = Duration::from_secs(60);
const LOG_BUDGET: usize = 64;

#[derive(Default)]
pub(super) struct Retention {
    seen: BTreeMap<String, Instant>,
    logged: BTreeMap<String, Instant>,
}

impl Retention {
    fn admit(&mut self, client: &str, now: Instant) -> Option<String> {
        if client == "other" {
            return None;
        }
        let evicted = if !self.seen.contains_key(client) && self.seen.len() >= MAX_CLIENTS - 1 {
            self.seen
                .iter()
                .filter(|(_, seen)| now.duration_since(**seen) >= IDLE)
                .min_by_key(|(_, seen)| **seen)
                .map(|(name, _)| name.clone())
        } else {
            None
        };
        if let Some(name) = &evicted {
            self.seen.remove(name);
        }
        if self.seen.contains_key(client) || self.seen.len() < MAX_CLIENTS - 1 {
            self.seen.insert(client.into(), now);
        }
        evicted
    }

    fn overflow_log(&mut self, client: &str, now: Instant) -> Option<String> {
        self.logged
            .retain(|_, seen| now.duration_since(*seen) < LOG_WINDOW);
        if self.logged.contains_key(client) || self.logged.len() >= LOG_BUDGET {
            return None;
        }
        self.logged.insert(client.into(), now);
        Some(
            serde_json::json!({
                "event": "http_client_overflow",
                "client": client,
                "bucket": "other",
                "timestamp": crate::time::now_iso(),
            })
            .to_string(),
        )
    }
}

impl Metrics {
    pub(super) fn observe_retained_client(
        &self,
        client: &str,
        task: &str,
        endpoint: &str,
        status: u16,
        seconds: f64,
    ) {
        self.observe_retained_client_at(client, task, endpoint, status, seconds, Instant::now());
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_retained_client_at(
        &self,
        client: &str,
        task: &str,
        endpoint: &str,
        status: u16,
        seconds: f64,
        now: Instant,
    ) {
        // Serialise admission and series replacement together. A concurrent late
        // observer must not restore a retired histogram after eviction.
        let mut retention = self.caller_retention.lock().unwrap();
        let mut map = self.clients.lock().unwrap();
        let mut histograms = self.client_durations.lock().unwrap();
        if let Some(old) = retention.admit(client, now) {
            let keys: Vec<_> = map
                .keys()
                .filter(|(name, _, _)| name == &old)
                .cloned()
                .collect();
            for key in keys {
                let (counts, seconds) = map.remove(&key).unwrap();
                let entry = map.entry(("other".into(), key.1, key.2)).or_default();
                for (total, count) in entry.0.iter_mut().zip(counts) {
                    *total += count;
                }
                entry.1 += seconds;
            }
            let keys: Vec<_> = histograms
                .keys()
                .filter(|(name, _)| name == &old)
                .cloned()
                .collect();
            for key in keys {
                let histogram = histograms.remove(&key).unwrap();
                histograms
                    .entry(("other".into(), key.1))
                    .or_default()
                    .merge(&histogram);
            }
        }
        let key = request_key(&map, client, task, endpoint);
        let log = (key.0 == "other" && client != "other")
            .then(|| retention.overflow_log(client, now))
            .flatten();
        let histogram_key = (key.0.clone(), key.2.clone());
        let entry = map.entry(key).or_default();
        entry.0[outcomes::classify(status)] += 1;
        entry.1 += seconds;
        histograms
            .entry(histogram_key)
            .or_default()
            .observe(seconds);
        drop(histograms);
        drop(map);
        drop(retention);
        if let Some(log) = log {
            eprintln!("{log}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_callers_yield_slots_and_preserve_totals_under_churn() {
        let metrics = Metrics::default();
        let start = Instant::now();
        for i in 0..31 {
            metrics.observe_retained_client_at(
                &format!("early{i}"),
                "task",
                "/query",
                200,
                1.0,
                start,
            );
        }
        // All holders are active: the 32nd name is initially folded.
        metrics.observe_retained_client_at("late", "task", "/query", 500, 2.0, start);
        assert!(metrics.clients.lock().unwrap().contains_key(&(
            "other".into(),
            "task".into(),
            "/query".into()
        )));
        for i in 0..100 {
            metrics.observe_retained_client_at(
                &format!("late{i}"),
                "task",
                "/query",
                200,
                1.0,
                start + IDLE * (i + 1),
            );
            let map = metrics.clients.lock().unwrap();
            assert!(map.contains_key(&(format!("late{i}"), "task".into(), "/query".into())));
            assert!(map.len() <= MAX_CLIENTS);
            assert!(metrics.client_durations.lock().unwrap().len() <= MAX_CLIENTS);
        }
        let map = metrics.clients.lock().unwrap();
        assert_eq!(
            map.values()
                .map(|(counts, _)| counts.iter().sum::<u64>())
                .sum::<u64>(),
            132
        );
        assert_eq!(map.values().map(|(_, seconds)| seconds).sum::<f64>(), 133.0);
        let mut rendered = String::new();
        for hist in metrics.client_durations.lock().unwrap().values() {
            hist.render(&mut rendered, "duration", "");
        }
        let count: u64 = rendered
            .lines()
            .filter(|line| line.starts_with("duration_count"))
            .map(|line| {
                line.split_whitespace()
                    .last()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            })
            .sum();
        assert_eq!(count, 132);
    }

    #[test]
    fn recent_activity_protects_holder_and_eviction_covers_every_route_and_task() {
        let metrics = Metrics::default();
        let start = Instant::now();
        for i in 0..31 {
            for route in ["/query", "/search"] {
                for task in ["one", "two"] {
                    metrics.observe_retained_client_at(
                        &format!("early{i}"),
                        task,
                        route,
                        503,
                        0.5,
                        start,
                    );
                }
            }
        }
        // Refresh one holder just before the idle threshold. Only idle holders
        // may yield, even though the refreshed name was admitted first.
        metrics.observe_retained_client_at(
            "early0",
            "one",
            "/query",
            200,
            0.5,
            start + IDLE - Duration::from_secs(1),
        );
        metrics.observe_retained_client_at("late", "one", "/query", 200, 0.5, start + IDLE);
        let map = metrics.clients.lock().unwrap();
        assert!(map.keys().any(|(name, _, _)| name == "early0"));
        assert!(map.keys().any(|(name, _, _)| name == "late"));
        assert_eq!(map.keys().filter(|(name, _, _)| name == "other").count(), 4);
        assert_eq!(
            map.values()
                .map(|(counts, _)| counts.iter().sum::<u64>())
                .sum::<u64>(),
            126
        );
        assert_eq!(
            map.keys()
                .map(|(name, _, _)| name)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            32
        );
        let histograms = metrics.client_durations.lock().unwrap();
        assert_eq!(histograms.len(), 63);
        assert_eq!(
            histograms
                .keys()
                .filter(|(name, _)| name == "other")
                .count(),
            2
        );
    }

    #[test]
    fn overflow_names_are_logged_with_bounded_state_and_rate() {
        let mut retention = Retention::default();
        let now = Instant::now();
        let log = retention.overflow_log("late-client", now).unwrap();
        let value: serde_json::Value = serde_json::from_str(&log).unwrap();
        assert_eq!(value["client"], "late-client");
        assert_eq!(value["event"], "http_client_overflow");
        assert!(retention.overflow_log("late-client", now).is_none());
        for i in 1..LOG_BUDGET {
            assert!(retention.overflow_log(&format!("client{i}"), now).is_some());
        }
        assert!(retention.overflow_log("excess", now).is_none());
        assert_eq!(retention.logged.len(), LOG_BUDGET);
        assert!(retention.overflow_log("excess", now + LOG_WINDOW).is_some());
        assert_eq!(retention.logged.len(), 1);
    }
}
