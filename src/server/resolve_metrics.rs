//! Bounded aggregates. Retain incomplete calls for coverage, never mix them
//! into phase totals. A count means the phase ran at least once in a call.
use super::*;
use std::{
    fmt::Write,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
struct Totals {
    calls: u64,
    phases: BTreeMap<Phase, (u64, u128)>,
}
type Clients = BTreeMap<String, BTreeMap<(Shape, &'static str), Totals>>;
static TOTALS: LazyLock<Mutex<Clients>> = LazyLock::new(Mutex::default);
static LATE: AtomicU64 = AtomicU64::new(0);

static HYBRID: LazyLock<Mutex<Clients>> = LazyLock::new(Mutex::default);
static HYBRID_LATE: AtomicU64 = AtomicU64::new(0);

pub(super) fn late(hybrid: bool) {
    let counter = if hybrid { &HYBRID_LATE } else { &LATE };
    counter.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn observe(client: &str, r: &Report, hybrid: bool) {
    let totals = if hybrid { &HYBRID } else { &TOTALS };
    record(&mut totals.lock(), client, r);
}

fn record(all: &mut Clients, client: &str, r: &Report) {
    let coverage = if r.route == Route::Unobserved {
        "unobserved"
    } else if !r.valid {
        "invalid"
    } else {
        "complete"
    };
    let total = quipu::metrics::client_bucket(all, client)
        .entry((r.shape, coverage))
        .or_default();
    total.calls += 1;
    if coverage == "complete" {
        for (&phase, &ns) in &r.phases_ns {
            let (count, sum) = total.phases.entry(phase).or_default();
            *count += 1;
            *sum += u128::from(ns);
        }
    }
}

pub(crate) fn render(out: &mut String) {
    for (name, late, totals) in [
        ("resolve", &LATE, &TOTALS),
        ("hybrid_search", &HYBRID_LATE, &HYBRID),
    ] {
        let _ = writeln!(
            out,
            "# TYPE quipu_{name}_late_total counter\nquipu_{name}_late_total {}",
            late.load(Ordering::Relaxed)
        );
        let _ = writeln!(
            out,
            "# TYPE quipu_{name}_requests_total counter\n# TYPE quipu_{name}_phase_seconds summary"
        );
        render_clients(out, &totals.lock(), name);
    }
}

fn render_clients(out: &mut String, all: &Clients, name: &str) {
    for (client, entries) in all {
        for ((shape, coverage), total) in entries {
            let labels = format!(
                "client=\"{client}\",shape={},coverage=\"{coverage}\"",
                serde_json::to_string(shape).unwrap()
            );
            let _ = writeln!(
                out,
                "quipu_{name}_requests_total{{{labels}}} {}",
                total.calls
            );
            for (phase, (count, sum)) in &total.phases {
                let phase = serde_json::to_string(phase).unwrap();
                let _ = writeln!(
                    out,
                    "quipu_{name}_phase_seconds_count{{{labels},phase={phase}}} {count}"
                );
                let _ = writeln!(
                    out,
                    "quipu_{name}_phase_seconds_sum{{{labels},phase={phase}}} {}.{:09}",
                    sum / 1_000_000_000,
                    sum % 1_000_000_000
                );
            }
        }
    }
}

#[test]
fn clients_are_safe_and_bounded_across_shapes() {
    let mut all = Clients::new();
    let mut report = Report::default();
    for client in ["Alpha/1", "Beta", "  ", "a\"\\b\nforged", &"x".repeat(100)] {
        record(&mut all, client, &report);
    }
    for i in 0..100 {
        report.shape = if i % 2 == 0 {
            Shape::Name
        } else {
            Shape::Properties
        };
        record(&mut all, &format!("caller-{i}"), &report);
    }
    record(&mut all, "alpha", &report);
    assert_eq!(all.len(), 32);
    assert_eq!(all["alpha"].len(), 2);
    assert_eq!(all["other"].values().map(|t| t.calls).sum::<u64>(), 74);
    let mut output = String::new();
    render_clients(&mut output, &all, "resolve");
    for name in ["alpha", "beta", "unattributed", "ab", &"x".repeat(32)] {
        assert!(output.contains(&format!("client=\"{name}\"")));
    }
    assert!(!output.contains("forged"));
}
