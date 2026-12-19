//! Coalesced off-request label rebuilds after unknown committed changes.
use super::SharedStore;
use parking_lot::Mutex;
use std::collections::BTreeMap;

pub(crate) const HEADER: &str = "x-quipu-read-worker-label-counters";
type Counts = [u64; 15];
type Workers = BTreeMap<u32, Counts>;
static WORKERS: Mutex<Workers> = Mutex::new(BTreeMap::new());

fn merge(workers: &mut Workers, pid: u32, counts: Counts) {
    // Responses can arrive out of order. Workers live for the primary's
    // lifetime, and only the selected, verified PID supplies a snapshot.
    for (last, current) in workers.entry(pid).or_default().iter_mut().zip(counts) {
        *last = (*last).max(current);
    }
}

pub(crate) fn receive(pid: u32, header: &str) {
    if let Ok(counts) = serde_json::from_str::<Counts>(header) {
        merge(&mut WORKERS.lock(), pid, counts);
    }
}

fn totals(workers: &Workers) -> Counts {
    let mut sums = [0u64; 15];
    for counts in workers.values() {
        for (sum, count) in sums.iter_mut().zip(counts) {
            *sum = sum.saturating_add(*count);
        }
    }
    sums
}

pub(crate) fn start(state: &SharedStore) {
    let mut wake = state.commit_wake.subscribe();
    let weak = std::sync::Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = wake.changed() => if changed.is_err() { break; },
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {},
            }
            let Some(state) = weak.upgrade() else {
                break;
            };
            // One worker, one scan at a time; watch coalesces bursts. A write
            // during the scan prevents publication; its hint triggers another.
            let result =
                tokio::task::spawn_blocking(move || state.read().prepare_resolution_index()).await;
            match result {
                Ok(Ok(_)) => {}
                error => eprintln!("resolution label warm failed: {error:?}"),
            }
        }
    });
}

/// `quipu_resolution_label_index_total{outcome}`, `..._warm_total{outcome}` and
/// `..._cleared_total{reason}` for the metrics page (aegis-wjo7): which path
/// each `/resolve` label lookup took, what each off-request warm did, and why
/// the commit hook left the shared cache empty.
pub(crate) fn render(out: &mut String) {
    use quipu::resolution::cache_counters as c;
    use std::fmt::Write as _;
    let mut workers = totals(&WORKERS.lock()).into_iter();
    for (name, help, label, counts) in [
        (
            "quipu_resolution_label_index_total",
            "Resolution label lookups by where they were answered from (aegis-wjo7).",
            "outcome",
            c::lookup_counts(),
        ),
        (
            "quipu_resolution_label_warm_total",
            "Off-request label warms by outcome (aegis-wjo7).",
            "outcome",
            c::warm_counts(),
        ),
        (
            "quipu_resolution_label_cache_cleared_total",
            "Commits after which the shared label cache was left empty, by reason (aegis-wjo7).",
            "reason",
            c::cleared_counts(),
        ),
    ] {
        let _ = writeln!(out, "# HELP {name} {help}");
        let _ = writeln!(out, "# TYPE {name} counter");
        for (value, local) in counts {
            let n = local.saturating_add(workers.next().expect("fixed counter table"));
            let _ = writeln!(out, "{name}{{{label}=\"{value}\"}} {n}");
        }
    }
}

#[test]
fn worker_snapshots_do_not_double_count_or_regress() {
    let mut workers = Workers::new();
    merge(&mut workers, 11, [3; 15]);
    merge(&mut workers, 11, [3; 15]);
    merge(&mut workers, 11, [1; 15]);
    merge(&mut workers, 12, [2; 15]);
    assert_eq!(totals(&workers), [5; 15]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn metrics_export_every_counter_series() {
        let mut out = String::new();
        super::render(&mut out);
        for (name, label, counts) in [
            (
                "quipu_resolution_label_index_total",
                "outcome",
                quipu::resolution::cache_counters::lookup_counts(),
            ),
            (
                "quipu_resolution_label_warm_total",
                "outcome",
                quipu::resolution::cache_counters::warm_counts(),
            ),
            (
                "quipu_resolution_label_cache_cleared_total",
                "reason",
                quipu::resolution::cache_counters::cleared_counts(),
            ),
        ] {
            assert!(out.contains(&format!("# HELP {name} ")));
            assert!(out.contains(&format!("# TYPE {name} counter\n")));
            for (value, _) in counts {
                let prefix = format!("{name}{{{label}=\"{value}\"}} ");
                let lines: Vec<_> = out
                    .lines()
                    .filter_map(|line| line.strip_prefix(&prefix))
                    .collect();
                assert_eq!(lines.len(), 1, "one series for {prefix}");
                lines[0].parse::<u64>().unwrap();
            }
        }
    }
}
