//! Load the shared vector copy before this process takes traffic.
//!
//! The load runs on its own thread and read-only connection, beside the rest
//! of startup. The listener waits for it up to
//! `[quipu.search] startup_warm_wait_ms`, then binds either way: the load has
//! no deadline of its own, so it still finishes and later searches use it.
use std::sync::mpsc;
use std::time::{Duration, Instant};

use quipu::vector::VectorWarm;

/// A load in progress, and how long the listener may wait for it.
pub(crate) struct Warming {
    done: mpsc::Receiver<()>,
    wait: Duration,
}

/// Start loading. Call once the store's search settings are applied.
pub(crate) fn start(
    store: &quipu::Store,
    db_path: &str,
    config: &quipu::QuipuConfig,
    args: &[String],
) -> Option<Warming> {
    // Another backend, or a private in-memory database, has nothing to load.
    if db_path == ":memory:"
        || !store.has_sqlite_vector_backend()
        || !store.search_config().shared_vector_copy
    {
        return None;
    }
    let reader = match reader(store, db_path, config) {
        Ok(reader) => reader,
        Err(error) => {
            eprintln!("vector copy: not loaded before serving: {error}");
            return None;
        }
    };
    let wait = if may_hold_listener(args) {
        config.search.startup_warm_wait_ms
    } else {
        0
    };
    spawn(Duration::from_millis(wait), move || {
        reader.warm_vector_search()
    })
}

/// A read-only connection for startup work, with this server's settings.
pub(super) fn reader(
    store: &quipu::Store,
    db_path: &str,
    config: &quipu::QuipuConfig,
) -> quipu::Result<quipu::Store> {
    let mut reader = quipu::Store::open_read_only(db_path)?;
    reader.adopt_read_config_from(store);
    if let Ok(Some(allocation)) = quipu::memory_budget::MemoryAllocation::for_server(&config.server)
    {
        reader.apply_memory_allocation(allocation)?;
    }
    Ok(reader)
}

/// The primary kills a read worker that is slow to answer its health check,
/// and a stdio client is waiting on its handshake: neither may be held up.
pub(super) fn may_hold_listener(args: &[String]) -> bool {
    !crate::process_pool::is_worker() && !args.iter().any(|a| a == "--mcp-stdio")
}

fn spawn(
    wait: Duration,
    load: impl FnOnce() -> quipu::Result<VectorWarm> + Send + 'static,
) -> Option<Warming> {
    let (finished, done) = mpsc::channel();
    let thread = std::thread::Builder::new().name("quipu-vector-warm".into());
    let spawned = thread.spawn(move || {
        if let Some(line) = report(&load()) {
            eprintln!("vector copy: {line}");
        }
        let _ = finished.send(());
    });
    match spawned {
        Ok(_) => Some(Warming { done, wait }),
        Err(error) => {
            eprintln!("vector copy: not loaded before serving: {error}");
            None
        }
    }
}

/// The log line for a finished load, if it left anything to report. A failed
/// load and a failed test search differ: only the first leaves no copy.
fn report(outcome: &quipu::Result<VectorWarm>) -> Option<String> {
    match outcome {
        Ok(VectorWarm::Ready { rows, load, search }) => Some(format!(
            "loaded {rows} vectors in {} ms, first search {} ms",
            load.as_millis(),
            search.as_millis()
        )),
        Ok(VectorWarm::SearchFailed { rows, load, error }) => Some(format!(
            "loaded {rows} vectors in {} ms, but the test search failed: {error}",
            load.as_millis()
        )),
        Ok(VectorWarm::Empty | VectorWarm::Disabled) => None,
        Ok(VectorWarm::Unavailable) => {
            Some("unavailable for this store; searches scan SQLite".into())
        }
        Err(error) => Some(format!("load failed, the first search retries it: {error}")),
    }
}

/// Hold the listener until the load ends or its wait runs out. Returns whether
/// the load had ended, whatever its outcome.
pub(crate) fn wait(warming: Option<Warming>) -> bool {
    let Some(Warming { done, wait }) = warming else {
        return true;
    };
    let start = Instant::now();
    // A panicking load drops its sender: that is an end too.
    let ended = !matches!(
        done.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    if !ended && !wait.is_zero() {
        eprintln!(
            "vector copy: still loading after {} ms; serving now, searches wait for it",
            start.elapsed().as_millis()
        );
    }
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_listener_waits_for_the_load() {
        let (release, held) = mpsc::channel::<()>();
        let warming = spawn(LONG, move || {
            held.recv().unwrap();
            Ok(VectorWarm::Empty)
        });
        let waiter = std::thread::spawn(move || wait(warming));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiter.is_finished(), "a running load holds the listener");
        release.send(()).unwrap();
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn an_expired_wait_serves_and_lets_the_load_finish() {
        let (release, held) = mpsc::channel::<()>();
        let (ended, outcome) = mpsc::channel();
        let warming = spawn(Duration::from_millis(20), move || {
            held.recv().unwrap();
            ended.send(()).unwrap();
            Ok(VectorWarm::Empty)
        });
        assert!(!wait(warming), "the wait is bounded");
        release.send(()).unwrap();
        outcome.recv_timeout(LONG).expect("the load was abandoned");
    }

    #[test]
    fn a_failed_or_panicking_load_still_serves() {
        let failed = spawn(LONG, || Err(quipu::Error::Store("synthetic".into())));
        assert!(wait(failed));
        let panicked = spawn(LONG, || panic!("synthetic"));
        assert!(wait(panicked));
        assert!(wait(None));
    }

    #[test]
    fn a_failed_load_and_a_failed_test_search_read_differently() {
        let load = Duration::from_millis(7);
        let ready = VectorWarm::Ready {
            rows: 3,
            load,
            search: Duration::from_millis(2),
        };
        assert_eq!(
            report(&Ok(ready)).unwrap(),
            "loaded 3 vectors in 7 ms, first search 2 ms"
        );
        let searched = VectorWarm::SearchFailed {
            rows: 3,
            load,
            error: "synthetic".into(),
        };
        assert_eq!(
            report(&Ok(searched)).unwrap(),
            "loaded 3 vectors in 7 ms, but the test search failed: synthetic"
        );
        let failed = report(&Err(quipu::Error::Store("synthetic".into()))).unwrap();
        assert!(failed.starts_with("load failed, the first search retries it: "));
        assert_eq!(report(&Ok(VectorWarm::Empty)), None);
    }

    #[test]
    fn a_configured_store_is_warm_before_the_listener_binds() {
        use quipu::vector::KnowledgeVectorStore as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db").to_str().unwrap().to_owned();
        let store = quipu::Store::open(&path).unwrap();
        let config = quipu::QuipuConfig::default();
        assert!(wait(start(&store, &path, &config, &[])), "an empty store");
        let id = store.intern("urn:warm:server").unwrap();
        store
            .embed_entity(id, "e", &[1.0, 2.0], "2026-01-01")
            .unwrap();
        let warming = start(&store, &path, &config, &[]);
        assert!(warming.is_some());
        assert!(wait(warming));
        let stdio = start(&store, &path, &config, &["--mcp-stdio".into()]);
        assert_eq!(stdio.unwrap().wait, Duration::ZERO);
        assert!(start(&store, ":memory:", &config, &[]).is_none());
    }
}
