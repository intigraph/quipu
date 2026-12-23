//! Explicit offline probe of the first searches after a process start.
//!
//! It builds a synthetic file-backed store, drops that file's pages from the
//! OS cache, and never opens a live store. `QUIPU_VECTOR_BENCH_ROWS` sets the
//! number of current rows (default 20k).
use std::time::Instant;

use crate::Store;
use crate::vector::{KnowledgeVectorStore, f32_slice_to_bytes};

const DIMS: usize = 384;
/// Concurrent first requests, as observed after a restart.
const CLIENTS: usize = 3;
const REQUEST_MS: u64 = 60_000;
/// The server's retention batch.
const PRUNE_BATCH: usize = 2_000;
const NOW: &str = "2026-11-02T00:00:00Z";
/// The deletion trigger before closed rows were exempted.
const EVERY_DELETE: &str = "DROP TRIGGER vector_cache_delete;
    CREATE TRIGGER vector_cache_delete AFTER DELETE ON vectors BEGIN
        UPDATE vector_cache_state SET epoch = epoch + 1 WHERE id = 1; END;";

fn fixture(path: &str, rows: usize) {
    let store = Store::open(path).unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    let text = "synthetic entity text ".repeat(20);
    let mut insert = |id: usize, from: &str, to: Option<&str>| {
        let embedding: Vec<f32> = (0..DIMS)
            .map(|d| ((id * 17 + d * 3) as f32 * 0.01).sin())
            .collect();
        store
            .conn
            .prepare_cached(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from,valid_to) \
                 VALUES(?1,?2,?3,?4,?5)",
            )
            .unwrap()
            .execute(rusqlite::params![
                id as i64,
                text,
                f32_slice_to_bytes(&embedding),
                from,
                to
            ])
            .unwrap();
    };
    for id in 0..PRUNE_BATCH * 4 {
        insert(id, "2020-01-01", Some("2020-02-01"));
    }
    for id in 0..rows {
        insert(id, "2026-01-01", None);
    }
    store.conn.execute_batch("COMMIT").unwrap();
    store
        .conn
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
}

/// Evict the database file from the OS page cache.
fn drop_pages(path: &str) {
    let ok = std::process::Command::new("dd")
        .args([&format!("if={path}"), "iflag=nocache", "count=0"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    assert!(ok, "cannot evict the fixture from the page cache");
}

fn query() -> Vec<f32> {
    (0..DIMS).map(|d| (d as f32 * 0.07).cos()).collect()
}

/// Free a finished arm's copy; the cache would otherwise hold every arm's.
fn forget(path: &str) {
    let store = Store::open_read_only(path).unwrap();
    store.vector_cache_slot().unwrap().write().take();
}

/// `CLIENTS` simultaneous requests on separate connections, in milliseconds.
fn burst(path: &str) -> Vec<u128> {
    let gate = std::sync::Barrier::new(CLIENTS);
    let mut times: Vec<u128> = std::thread::scope(|scope| {
        let clients: Vec<_> = (0..CLIENTS)
            .map(|_| {
                scope.spawn(|| {
                    let reader = Store::open_read_only(path).unwrap();
                    gate.wait();
                    let start = Instant::now();
                    let _deadline = crate::time::set_request_deadline(Some(
                        crate::time::Deadline::after_millis(REQUEST_MS),
                    ));
                    let result = reader.vector_search(&query(), 10, None);
                    if let Err(error) = &result {
                        println!("request failed: {error}");
                    }
                    start.elapsed().as_millis()
                })
            })
            .collect();
        clients.into_iter().map(|c| c.join().unwrap()).collect()
    });
    times.sort_unstable();
    times
}

#[test]
#[ignore = "explicit offline release benchmark; writes a large temporary store"]
fn first_searches_after_start() {
    let rows = std::env::var("QUIPU_VECTOR_BENCH_ROWS")
        .ok()
        .map_or(20_000, |n| n.parse::<usize>().unwrap());
    let dir = tempfile::tempdir().unwrap();
    // Each arm uses its own file, and so its own cold copy.
    let base = dir.path().join("cold.db");
    fixture(base.to_str().unwrap(), rows);
    for round in 0..2 {
        let arm = |name: &str| {
            let path = dir.path().join(format!("{name}-{round}.db"));
            std::fs::copy(&base, &path).unwrap();
            std::fs::File::open(&path).unwrap().sync_all().unwrap();
            path.to_str().unwrap().to_owned()
        };

        let lazy = arm("lazy");
        drop_pages(&lazy);
        println!(
            "round={round} rows={rows} lazy first_burst_ms={:?}",
            burst(&lazy)
        );
        println!(
            "round={round} rows={rows} lazy second_burst_ms={:?}",
            burst(&lazy)
        );

        let store = Store::open(&lazy).unwrap();
        store.conn.execute_batch(EVERY_DELETE).unwrap();
        burst(&lazy);
        store
            .prune_superseded_vectors(30, NOW, PRUNE_BATCH)
            .unwrap();
        println!(
            "round={round} rows={rows} every_delete after_prune_burst_ms={:?}",
            burst(&lazy)
        );
        forget(&lazy);
        std::fs::remove_file(&lazy).unwrap();

        // The listener opened before the load ended.
        let during = arm("during");
        drop_pages(&during);
        let loader = Store::open_read_only(&during).unwrap();
        let loading = std::thread::spawn(move || loader.warm_vector_search().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(300));
        println!(
            "round={round} rows={rows} during_load first_burst_ms={:?}",
            burst(&during)
        );
        println!(
            "round={round} rows={rows} during_load load={:?}",
            loading.join().unwrap()
        );
        forget(&during);
        std::fs::remove_file(&during).unwrap();

        let warm = arm("warm");
        drop_pages(&warm);
        let loader = Store::open_read_only(&warm).unwrap();
        println!(
            "round={round} rows={rows} warm load={:?}",
            loader.warm_vector_search().unwrap()
        );
        drop(loader);
        println!(
            "round={round} rows={rows} warm first_burst_ms={:?}",
            burst(&warm)
        );
        let store = Store::open(&warm).unwrap();
        store
            .prune_superseded_vectors(30, NOW, PRUNE_BATCH)
            .unwrap();
        println!(
            "round={round} rows={rows} closed_exempt after_prune_burst_ms={:?}",
            burst(&warm)
        );
        forget(&warm);
        std::fs::remove_file(&warm).unwrap();
    }
}
