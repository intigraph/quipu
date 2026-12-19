//! Reclaim idle HTTP caller slots without losing accumulated observations.
use super::{MAX_CLIENTS, Metrics, outcomes, request_key};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(30 * 60);
const LOG_WINDOW: Duration = Duration::from_secs(60);
const LOG_BUDGET: usize = 64;

// One label always belongs to the overflow bucket.
const NAMED_SLOTS: usize = MAX_CLIENTS - 1;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MetricsConfig {
    #[serde(default, deserialize_with = "declared_clients")]
    declared_clients: BTreeSet<String>,
}

fn declared_clients<'de, D: serde::Deserializer<'de>>(de: D) -> Result<BTreeSet<String>, D::Error> {
    use serde::de::Error;
    let names = Vec::<String>::deserialize(de)?;
    if names.len() > NAMED_SLOTS {
        return Err(D::Error::custom(format!(
            "declared_clients exceeds {NAMED_SLOTS} named slots"
        )));
    }
    let mut clients = BTreeSet::new();
    for name in names {
        if name == "other"
            || super::normalize_client(Some(&name), None) != name
            || !clients.insert(name)
        {
            return Err(D::Error::custom(
                "declared_clients requires unique normalized labels excluding other",
            ));
        }
    }
    Ok(clients)
}

#[derive(Default)]
pub(super) struct Retention {
    declared: BTreeSet<String>,
    seen: BTreeMap<String, Instant>,
    logged: BTreeMap<String, Instant>,
}

impl Retention {
    fn admit(&mut self, client: &str, now: Instant) -> Option<String> {
        if client == "other" || self.declared.contains(client) {
            return None;
        }
        let capacity = NAMED_SLOTS - self.declared.len();
        let evicted = if !self.seen.contains_key(client) && self.seen.len() >= capacity {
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
        if self.seen.contains_key(client) || self.seen.len() < capacity {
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
    /// Install reservations at startup before serving any HTTP requests.
    pub fn configure_clients(&self, config: &MetricsConfig) {
        let mut retention = self.caller_retention.lock().unwrap();
        assert!(
            retention.seen.is_empty(),
            "configure clients before serving"
        );
        retention.declared.clone_from(&config.declared_clients);
    }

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
        let label = if retention.declared.contains(client) || retention.seen.contains_key(client) {
            client
        } else {
            "other"
        };
        let key = request_key(&map, label, task, endpoint);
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

    fn configured(toml: &str) -> Metrics {
        let config: crate::config_load::ConfigFile = toml::from_str(toml).unwrap();
        let metrics = Metrics::default();
        metrics.configure_clients(&config.quipu.request_metrics);
        metrics
    }

    fn observe(metrics: &Metrics, name: &str, now: Instant) {
        metrics.observe_retained_client_at(name, "task", "/query", 200, 1.0, now);
    }

    fn count(metrics: &Metrics, name: &str) -> u64 {
        metrics.clients.lock().unwrap()[&(name.into(), "task".into(), "/query".into())]
            .0
            .iter()
            .sum()
    }

    #[test]
    fn idle_declared_client_keeps_its_series_when_an_idle_peer_is_evicted() {
        let metrics = configured("[quipu.metrics]\ndeclared_clients = ['fixed']");
        let start = Instant::now();
        observe(&metrics, "fixed", start);
        for i in 1..NAMED_SLOTS {
            observe(
                &metrics,
                &format!("peer{i}"),
                start + Duration::from_secs(1),
            );
        }
        let later = start + IDLE + Duration::from_secs(1);
        observe(&metrics, "new", later);
        observe(&metrics, "fixed", later);
        assert_eq!(count(&metrics, "fixed"), 2);
        assert_eq!(count(&metrics, "new"), 1);
        assert_eq!(count(&metrics, "other"), 1);
        assert!(metrics.render(0, 0, 0, None).contains(
            r#"quipu_http_client_request_duration_seconds_count{client="fixed",endpoint="/query"} 2"#));
    }

    #[test]
    fn flood_cannot_take_an_unused_reservation() {
        let metrics = configured("[quipu.metrics]\ndeclared_clients = ['fixed']");
        let now = Instant::now();
        for i in 0..MAX_CLIENTS * 4 {
            observe(&metrics, &format!("peer{i}"), now);
        }
        observe(&metrics, "fixed", now);
        assert_eq!(count(&metrics, "fixed"), 1);
        assert_eq!(
            count(&metrics, "other"),
            (MAX_CLIENTS * 4 - (NAMED_SLOTS - 1)) as u64
        );
        assert_eq!(metrics.clients.lock().unwrap().len(), MAX_CLIENTS);
        assert_eq!(metrics.client_durations.lock().unwrap().len(), MAX_CLIENTS);
    }

    #[test]
    fn absent_and_empty_declarations_keep_all_named_slots_reclaimable() {
        for config in ["", "[quipu.metrics]\ndeclared_clients = []"] {
            let metrics = configured(config);
            let now = Instant::now();
            for i in 0..NAMED_SLOTS {
                observe(&metrics, &format!("peer{i}"), now);
            }
            assert_eq!(metrics.clients.lock().unwrap().len(), NAMED_SLOTS);
            observe(&metrics, "late", now);
            assert_eq!(count(&metrics, "other"), 1);
            observe(&metrics, "late", now + IDLE);
            assert_eq!(count(&metrics, "late"), 1);
            assert_eq!(count(&metrics, "other"), 2);
        }
    }

    #[test]
    fn declarations_must_fit_alongside_overflow() {
        let names = (0..MAX_CLIENTS)
            .map(|i| format!("'peer{i}'"))
            .collect::<Vec<_>>();
        let parse = |n| {
            toml::from_str::<crate::config_load::ConfigFile>(&format!(
                "[quipu.metrics]\ndeclared_clients = [{}]",
                names[..n].join(",")
            ))
        };
        assert!(parse(NAMED_SLOTS).is_ok());
        assert!(parse(MAX_CLIENTS).is_err());
    }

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
