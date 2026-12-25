//! Replay the shape history before this process takes traffic.
//!
//! Every compact response needs the prefix bindings the history established.
//! The replay runs once, on its own thread and read-only connection, into the
//! memo that all of this database's connections share. The listener waits for
//! it up to `[quipu.search] startup_warm_wait_ms`, counted from its start, and
//! then binds either way. A replay that outlasts the wait still finishes, and
//! a query that needs it meanwhile waits for it rather than running its own.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use quipu::metrics::prefix_warm::{self, PrefixWarm};

/// A replay in progress, and how long the listener may wait for it.
pub(crate) struct Warming {
    done: mpsc::Receiver<()>,
    started: Instant,
    wait: Duration,
    report: Arc<Report>,
}

/// The one outcome a start reports, as one log line and one counter step.
#[derive(Default)]
struct Report(AtomicBool);

impl Report {
    /// Returns whether this was the first outcome, and so the one reported.
    fn once(&self, outcome: PrefixWarm, line: &str) -> bool {
        let first = !self.0.swap(true, Ordering::AcqRel);
        if first {
            prefix_warm::observe(outcome);
            eprintln!("prefix bindings: {line}");
        }
        first
    }
}

/// Start the replay. Call once the store is configured, beside the vector load.
pub(crate) fn start(
    store: &quipu::Store,
    db_path: &str,
    config: &quipu::QuipuConfig,
    args: &[String],
) -> Option<Warming> {
    // A private in-memory database has no other connection to share with.
    if db_path == ":memory:" {
        return None;
    }
    // The writer lives as long as the process, and so do the bindings.
    store.hold_prefix_bindings();
    let wait = if super::vector_warm::may_hold_listener(args) {
        config.search.startup_warm_wait_ms
    } else {
        0
    };
    let reader = super::vector_warm::reader(store, db_path, config);
    Some(spawn(Duration::from_millis(wait), move || {
        quipu::compact::PrefixMap::from_store(&reader?).map(drop)
    }))
}

fn spawn(wait: Duration, replay: impl FnOnce() -> quipu::Result<()> + Send + 'static) -> Warming {
    let (finished, done) = mpsc::channel();
    let report = Arc::new(Report::default());
    let started = Instant::now();
    let shared = Arc::clone(&report);
    let thread = std::thread::Builder::new().name("quipu-prefix-warm".into());
    let spawned = thread.spawn(move || {
        match replay() {
            Ok(()) => shared.once(
                PrefixWarm::Ready,
                &format!(
                    "replayed the shape history in {} ms",
                    started.elapsed().as_millis()
                ),
            ),
            Err(error) => shared.once(PrefixWarm::Failed, &failed(&error)),
        };
        let _ = finished.send(());
    });
    if let Err(error) = spawned {
        report.once(PrefixWarm::Failed, &failed(&error));
    }
    Warming {
        done,
        started,
        wait,
        report,
    }
}

fn failed(error: &dyn std::fmt::Display) -> String {
    format!("startup replay failed, the first compact query retries it: {error}")
}

/// Hold the listener until the replay ends or its wait runs out. Returns
/// whether the replay had ended, whatever its outcome.
pub(crate) fn wait(warming: Option<Warming>) -> bool {
    let Some(warming) = warming else {
        return true;
    };
    let left = warming.wait.saturating_sub(warming.started.elapsed());
    match warming.done.recv_timeout(left) {
        Ok(()) => true,
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            // The thread ended without a result: it panicked or never ran.
            warming
                .report
                .once(PrefixWarm::Failed, &failed(&"the replay stopped"));
            true
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if !warming.wait.is_zero() {
                warming.report.once(
                    PrefixWarm::Late,
                    &format!(
                        "still replaying after {} ms; serving now, compact queries wait for it",
                        warming.started.elapsed().as_millis()
                    ),
                );
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    /// The counters are process-wide, so tests that move them take turns.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn counts() -> [u64; 3] {
        prefix_warm::counts()
    }

    #[test]
    fn each_start_serves_and_reports_one_outcome() {
        let _serial = SERIAL.lock().unwrap();
        let before = counts();
        assert!(wait(None));

        // Ready: the listener waits for the replay.
        let (release, held) = mpsc::channel::<()>();
        let warming = spawn(LONG, move || {
            held.recv().unwrap();
            Ok(())
        });
        let waiter = std::thread::spawn(move || wait(Some(warming)));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiter.is_finished(), "a running replay holds the listener");
        release.send(()).unwrap();
        assert!(waiter.join().unwrap());

        // Late: the wait is bounded, and the replay still finishes. It has
        // been reported, so its end adds nothing.
        let (release, held) = mpsc::channel::<()>();
        let (ended, outcome) = mpsc::channel();
        let warming = spawn(Duration::from_millis(20), move || {
            held.recv().unwrap();
            ended.send(()).unwrap();
            Err(quipu::Error::Store("synthetic".into()))
        });
        let report = Arc::clone(&warming.report);
        assert!(!wait(Some(warming)));
        assert!(!report.once(PrefixWarm::Failed, "never printed"));
        release.send(()).unwrap();
        outcome
            .recv_timeout(LONG)
            .expect("the replay was abandoned");

        // Failed, by error and by panic.
        assert!(wait(Some(spawn(LONG, || {
            Err(quipu::Error::Store("synthetic".into()))
        }))));
        assert!(wait(Some(spawn(LONG, || panic!("synthetic")))));

        let after = counts();
        let steps: Vec<u64> = after.iter().zip(before).map(|(a, b)| a - b).collect();
        assert_eq!(steps, [1, 1, 2], "ready, late, failed");
    }

    #[test]
    fn a_stdio_server_does_not_wait_for_the_replay() {
        let _serial = SERIAL.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db").to_str().unwrap().to_owned();
        let store = quipu::Store::open(&path).unwrap();
        let config = quipu::QuipuConfig::default();
        let stdio = start(&store, &path, &config, &["--mcp-stdio".into()]).unwrap();
        assert_eq!(stdio.wait, Duration::ZERO);
        let held = start(&store, &path, &config, &[]).unwrap();
        assert_eq!(held.wait, Duration::from_secs(5));
        for warming in [stdio, held] {
            warming.done.recv_timeout(LONG).unwrap();
        }
        assert!(start(&store, ":memory:", &config, &[]).is_none());
    }
}
