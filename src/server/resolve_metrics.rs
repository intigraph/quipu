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
type Key = (&'static str, Shape, &'static str);
static TOTALS: LazyLock<Mutex<BTreeMap<Key, Totals>>> = LazyLock::new(Mutex::default);
static LATE: AtomicU64 = AtomicU64::new(0);

pub(super) fn late() {
    LATE.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn observe(client: &str, r: &Report) {
    let client = match client {
        "seeds" => "seeds",
        "unattributed" => "unattributed",
        _ => "other",
    };
    let coverage = if r.route == Route::Unobserved {
        "unobserved"
    } else if !r.valid {
        "invalid"
    } else {
        "complete"
    };
    let mut all = TOTALS.lock();
    let total = all.entry((client, r.shape, coverage)).or_default();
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
    let _ = writeln!(
        out,
        "# TYPE quipu_resolve_late_total counter\nquipu_resolve_late_total {}",
        LATE.load(Ordering::Relaxed)
    );
    out.push_str(
        "# TYPE quipu_resolve_requests_total counter\n# TYPE quipu_resolve_phase_seconds summary\n",
    );
    for ((client, shape, coverage), total) in TOTALS.lock().iter() {
        let labels = format!(
            "client=\"{client}\",shape={},coverage=\"{coverage}\"",
            serde_json::to_string(shape).unwrap()
        );
        let _ = writeln!(
            out,
            "quipu_resolve_requests_total{{{labels}}} {}",
            total.calls
        );
        for (phase, (count, sum)) in &total.phases {
            let phase = serde_json::to_string(phase).unwrap();
            let _ = writeln!(
                out,
                "quipu_resolve_phase_seconds_count{{{labels},phase={phase}}} {count}"
            );
            let _ = writeln!(
                out,
                "quipu_resolve_phase_seconds_sum{{{labels},phase={phase}}} {}.{:09}",
                sum / 1_000_000_000,
                sum % 1_000_000_000
            );
        }
    }
}
