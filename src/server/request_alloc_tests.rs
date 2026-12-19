use super::*;

const MIB: u64 = 1 << 20;

/// Run `f` inside a span on a fresh thread, as request work runs, and return
/// what the span measured.
fn measured(slot: Option<Arc<Slot>>, f: impl FnOnce() + Send + 'static) -> Option<Usage> {
    std::thread::spawn(move || {
        let span = Span::begin(slot);
        f();
        span.usage()
    })
    .join()
    .unwrap()
}

fn hold(bytes: u64) {
    let buffer = std::hint::black_box(vec![7_u8; usize::try_from(bytes).unwrap()]);
    drop(buffer);
}

#[test]
fn counters_see_an_allocation_its_total_and_its_high_water() {
    let usage = measured(None, || hold(8 * MIB)).expect("jemalloc counters on this build");
    assert!(usage.alloc_bytes_total >= 8 * MIB, "{usage:?}");
    assert!(usage.peak_alloc_bytes >= 8 * MIB, "{usage:?}");
    // Freed again: the total keeps it, the high-water keeps it, and an idle
    // span on the same kind of thread reports neither.
    let idle = measured(None, || {}).unwrap();
    assert!(idle.alloc_bytes_total < MIB, "{idle:?}");
    assert!(idle.peak_alloc_bytes < MIB, "{idle:?}");
}

#[test]
fn peak_is_the_high_water_not_the_sum() {
    // Four 4 MiB buffers, one at a time: 16 MiB allocated, about 4 MiB held.
    let usage = measured(None, || {
        for _ in 0..4 {
            hold(4 * MIB);
        }
    })
    .unwrap();
    assert!(usage.alloc_bytes_total >= 16 * MIB, "{usage:?}");
    assert!(usage.peak_alloc_bytes >= 4 * MIB, "{usage:?}");
    assert!(usage.peak_alloc_bytes < 8 * MIB, "{usage:?}");
}

#[test]
fn the_peak_is_reset_per_span_on_a_reused_thread() {
    let (first, second) = std::thread::spawn(|| {
        let first = {
            let span = Span::begin(None);
            hold(8 * MIB);
            span.usage().unwrap()
        };
        let second = {
            let span = Span::begin(None);
            span.usage().unwrap()
        };
        (first, second)
    })
    .join()
    .unwrap();
    assert!(first.peak_alloc_bytes >= 8 * MIB, "{first:?}");
    assert!(second.peak_alloc_bytes < MIB, "{second:?}");
    assert!(second.alloc_bytes_total < MIB, "{second:?}");
}

#[test]
fn thread_usage_is_none_outside_a_span() {
    std::thread::spawn(|| {
        assert!(thread_usage().is_none());
        let span = Span::begin(None);
        hold(2 * MIB);
        assert!(thread_usage().unwrap().alloc_bytes_total >= 2 * MIB);
        drop(span);
        assert!(thread_usage().is_none());
    })
    .join()
    .unwrap();
}

#[test]
fn spans_fold_into_their_request_slot() {
    let registration = Registration::begin(91, "c", "t", "/query");
    for _ in 0..2 {
        measured(Some(registration.0.clone()), || hold(3 * MIB));
    }
    let mut log = json!({});
    registration.annotate(&mut log);
    assert!(
        log["request_alloc_bytes"].as_u64().unwrap() >= 6 * MIB,
        "{log}"
    );
    let peak = log["request_peak_alloc_bytes"].as_u64().unwrap();
    assert!((3 * MIB..6 * MIB).contains(&peak), "{log}");
}

fn records_for(request_id: u64) -> Vec<Value> {
    snapshot(1, 1)
        .into_iter()
        .filter(|r| r["request_id"] == request_id)
        .collect()
}

/// The snapshot reads a running worker's allocation from another thread, and
/// keeps an abandoned request visible while its worker still runs.
#[test]
fn snapshot_names_a_running_request_and_its_allocation_so_far() {
    let registration = Registration::begin(92, "client-x", "task-y", "/search");
    let slot = registration.0.clone();
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let worker = std::thread::spawn(move || {
        let _span = Span::begin(Some(slot));
        let buffer = std::hint::black_box(vec![3_u8; 12 << 20]);
        held_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        drop(buffer);
    });
    held_rx.recv().unwrap();
    drop(registration);
    let records = records_for(92);
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0];
    assert_eq!(record["event"], "request_inflight_snapshot");
    assert_eq!(record["client"], "client-x");
    assert_eq!(record["task"], "task-y");
    assert_eq!(record["endpoint"], "/search");
    assert_eq!(record["http_open"], false);
    assert_eq!(record["live_workers"], 1);
    assert!(record["elapsed_ms"].is_u64());
    assert!(
        record["alloc_bytes_so_far"].as_u64().unwrap() >= 12 * MIB,
        "{record}"
    );
    assert!(
        record["live_net_alloc_bytes"].as_i64().unwrap() >= 12 << 20,
        "{record}"
    );
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    // Both sides gone: the request leaves the registry.
    assert!(records_for(92).is_empty());
}

#[test]
fn an_empty_snapshot_still_records_that_nothing_was_in_flight() {
    // Other tests may have requests registered; only the shape is checked.
    let records = snapshot(7, 5);
    assert!(!records.is_empty());
    for record in &records {
        assert_eq!(record["rss_bytes"], 7);
        assert_eq!(record["threshold_bytes"], 5);
        assert!(record["inflight_requests"].is_u64());
    }
}

#[test]
fn the_watcher_fires_over_threshold_at_most_once_per_interval() {
    let t0 = Instant::now();
    let mut last = None;
    assert!(
        watch_tick(5, 6, t0, &mut last).is_empty(),
        "under threshold"
    );
    assert!(last.is_none());
    assert!(!watch_tick(6, 6, t0, &mut last).is_empty(), "at threshold");
    assert!(watch_tick(9, 6, t0 + Duration::from_secs(9), &mut last).is_empty());
    assert!(!watch_tick(9, 6, t0 + Duration::from_secs(10), &mut last).is_empty());
    let mut never = None;
    assert!(
        watch_tick(u64::MAX, 0, t0, &mut never).is_empty(),
        "0 disables"
    );
}

#[test]
fn the_default_threshold_is_six_gib() {
    assert_eq!(
        quipu::config::ServerConfig::default().inflight_snapshot_rss_bytes,
        6 * 1024 * 1024 * 1024
    );
}
