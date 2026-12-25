//! Reactive observer time per write, and rule outcomes by rule id.
//!
//! The histograms carry no label; the counters carry the rule id alone, folded
//! by [`RuleTallies`] into at most [`observers::MAX_RULES`] values. Every known
//! rule exports all three counters, zeros included, so a first skip or failure
//! has a baseline to increase from.
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use crate::write_observation::observers::{self, Costs, RuleTallies};

/// Sub-millisecond to seconds, with an edge exactly at the 100 ms alert line.
const BUCKETS: [f64; 12] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0,
];

/// Observer, metric name, help text.
const HISTOGRAMS: [(&str, &str, &str); 2] = [
    (
        observers::DATALOG,
        "quipu_reactive_reasoner_seconds",
        "Time the reactive Datalog reasoner took per committed write, without the observers its own writes notified.",
    ),
    (
        observers::OWL,
        "quipu_reactive_owl_seconds",
        "Time reactive OWL materialization took per committed write, without the observers its own writes notified.",
    ),
];

#[derive(Default)]
struct Hist {
    counts: [u64; BUCKETS.len()],
    sum: f64,
    total: u64,
}

#[derive(Default)]
struct Totals {
    seconds: [Hist; HISTOGRAMS.len()],
    rules: RuleTallies,
}

#[derive(Default)]
pub(super) struct ReactiveMetrics(Mutex<Totals>);

impl ReactiveMetrics {
    fn observe(&self, costs: &Costs) {
        let mut totals = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for (i, (observer, ..)) in HISTOGRAMS.iter().enumerate() {
            let Some(cost) = costs.get(observer) else {
                continue;
            };
            let seconds = cost.elapsed.as_secs_f64();
            let hist = &mut totals.seconds[i];
            if let Some(bucket) = BUCKETS.iter().position(|bound| seconds <= *bound) {
                hist.counts[bucket] += 1;
            }
            hist.sum += seconds;
            hist.total += 1;
            totals.rules.merge(&cost.rules);
        }
    }

    fn register<'a>(&self, ids: impl Iterator<Item = &'a str>) {
        let mut totals = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            totals.rules.entry(id);
        }
    }

    pub(super) fn render(&self, out: &mut String) {
        let totals = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for ((_, name, help), hist) in HISTOGRAMS.iter().zip(&totals.seconds) {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} histogram");
            let mut cumulative = 0;
            for (bound, count) in BUCKETS.iter().zip(hist.counts) {
                cumulative += count;
                let _ = writeln!(out, "{name}_bucket{{le=\"{bound}\"}} {cumulative}");
            }
            let _ = writeln!(
                out,
                "{name}_bucket{{le=\"+Inf\"}} {total}\n{name}_sum {}\n{name}_count {total}",
                hist.sum,
                total = hist.total
            );
        }
        let counters = [
            (
                "wakes",
                "Times a committed write selected the reactive rule for re-evaluation.",
            ),
            (
                "skips",
                "Wakes of the reactive rule that could derive nothing: unknown head constant, unsupported shape, or not reached after another rule failed.",
            ),
            (
                "failures",
                "Wakes of the reactive rule whose evaluation or write returned an error.",
            ),
        ];
        for (event, help) in counters {
            let name = format!("quipu_reactive_rule_{event}_total");
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} counter");
            for (rule, tally) in totals.rules.iter() {
                let n = match event {
                    "wakes" => tally.wakes,
                    "skips" => tally.skips,
                    _ => tally.failures,
                };
                let _ = writeln!(out, "{name}{{rule=\"{rule}\"}} {n}");
            }
        }
    }
}

/// Record the observers of one committed write.
pub(crate) fn observe(costs: &Costs) {
    crate::metrics::metrics().writes.reactive.observe(costs);
}

/// Export zeros for loaded rules before their first wake.
#[cfg_attr(not(feature = "reactive-reasoner"), allow(dead_code))]
pub(crate) fn register<'a>(ids: impl Iterator<Item = &'a str>) {
    crate::metrics::metrics().writes.reactive.register(ids);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_observation::observers::MAX_RULES;

    fn series(metrics: &ReactiveMetrics) -> String {
        let mut out = String::new();
        metrics.render(&mut out);
        out
    }

    #[test]
    fn rule_labels_are_bounded_and_never_carry_an_iri() {
        let metrics = ReactiveMetrics::default();
        let ids: Vec<String> = (0..500).map(|i| format!("R{i:03}")).collect();
        metrics.register(ids.iter().map(String::as_str));
        metrics.register(
            [
                "https://example.org/secret",
                "",
                "a\"b",
                "a\nb",
                &"x".repeat(65),
            ]
            .into_iter(),
        );
        let text = series(&metrics);
        assert_eq!(
            text.matches("quipu_reactive_rule_skips_total{").count(),
            MAX_RULES
        );
        assert!(text.contains("quipu_reactive_rule_wakes_total{rule=\"R000\"} 0"));
        assert!(text.contains("quipu_reactive_rule_wakes_total{rule=\"other\"} 0"));
        assert!(!text.contains("secret") && !text.contains("xxx"));
    }

    #[test]
    fn histograms_have_an_edge_at_the_alert_line() {
        let text = series(&ReactiveMetrics::default());
        for name in [
            "quipu_reactive_reasoner_seconds",
            "quipu_reactive_owl_seconds",
        ] {
            assert!(text.contains(&format!("{name}_bucket{{le=\"0.1\"}} 0")));
            assert!(text.contains(&format!("{name}_count 0")));
        }
    }
}
