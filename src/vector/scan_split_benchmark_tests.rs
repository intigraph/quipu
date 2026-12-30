//! Where a current-vector scan spends its time: reading rows, decoding the
//! bytes, or scoring them; and, for the shared copy, checking identities,
//! building or scoring. Runs on the file the five-graph probe generated
//! (`QUIPU_FIVE_GRAPH_DB`), alone and with five readers at once.
use std::hint::black_box;
use std::time::Instant;

use crate::Store;
use crate::vector::{compact, scoring, squared_norm};

const WIDE_SQL: &str = "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL";

fn evict(path: &str) {
    let evicted = std::process::Command::new("dd")
        .args([&format!("if={path}"), "iflag=nocache", "count=0"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    assert!(evicted);
}

fn each(store: &Store, sql: &str, mut row: impl FnMut(i64, &[u8])) {
    let mut stmt = store.conn.prepare(sql).unwrap();
    let mut rows = stmt.query([]).unwrap();
    while let Some(r) = rows.next().unwrap() {
        row(r.get(0).unwrap(), r.get_ref(1).unwrap().as_blob().unwrap());
    }
}

fn step(store: &Store, sql: &str, name: &str, query: &[f32]) {
    match name {
        "read" => each(store, sql, |id, blob| {
            black_box((id, blob.first()));
        }),
        "read+decode" => {
            let mut buffer: Vec<f32> = Vec::new();
            each(store, sql, |id, blob| {
                buffer.clear();
                let (chunks, _) = blob.as_chunks::<4>();
                buffer.extend(chunks.iter().map(|c| f32::from_le_bytes(*c)));
                black_box((id, &buffer));
            });
        }
        _ => {
            let norm = squared_norm(query).sqrt();
            let mut scored = Vec::new();
            each(store, sql, |id, blob| {
                scored.push((id, scoring::cosine_bytes(query, blob, norm)));
            });
            black_box(&scored);
        }
    }
}

/// Median milliseconds of the slowest of `readers` concurrent runs.
fn concurrent(
    path: &str,
    readers: usize,
    rounds: usize,
    cold: bool,
    work: impl Fn(&Store) + Sync,
) -> f64 {
    let mut samples: Vec<f64> = (0..rounds)
        .map(|_| {
            if cold {
                evict(path);
            }
            let gate = std::sync::Barrier::new(readers);
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..readers)
                    .map(|_| {
                        scope.spawn(|| {
                            let store = Store::open_read_only(path).unwrap();
                            gate.wait();
                            let start = Instant::now();
                            work(&store);
                            start.elapsed().as_secs_f64() * 1000.0
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .fold(0.0, f64::max)
            })
        })
        .collect();
    samples.sort_by(f64::total_cmp);
    samples[rounds / 2]
}

#[test]
#[ignore = "offline split of the scan phase on the generated five-graph file"]
fn scan_phase_split() {
    let path = std::env::var("QUIPU_FIVE_GRAPH_DB").expect("QUIPU_FIVE_GRAPH_DB");
    let query: Vec<f32> = (0..384).map(|d| (d as f32 * 0.07).cos()).collect();
    for (table, sql) in [("vectors", WIDE_SQL), ("mirror", compact::SCAN_SQL)] {
        for readers in [1, 5] {
            for (cold, rounds) in [(true, 3), (false, 5)] {
                let ms: Vec<String> = ["read", "read+decode", "read+score"]
                    .iter()
                    .map(|name| {
                        let ms = concurrent(&path, readers, rounds, cold, |store| {
                            step(store, sql, name, &query);
                        });
                        format!("{name}={ms:.0}")
                    })
                    .collect();
                println!(
                    "table={table} readers={readers} cold={cold} ms {}",
                    ms.join(" ")
                );
            }
        }
    }
    let keeper = Store::open_read_only(&path).unwrap();
    let start = Instant::now();
    keeper.load_current_copy().unwrap().unwrap();
    println!(
        "copy build_ms={:.0}",
        start.elapsed().as_secs_f64() * 1000.0
    );
    for readers in [1, 5] {
        let check = concurrent(&path, readers, 9, false, |store| {
            black_box(store.current_vector_identities().unwrap());
        });
        let cold = concurrent(&path, readers, 3, true, |store| {
            black_box(store.current_vector_identities().unwrap());
        });
        let slot = keeper.vector_cache_slot().unwrap();
        let score = concurrent(&path, readers, 9, false, |_| {
            black_box(slot.read().as_ref().unwrap().score(&query, None).unwrap());
        });
        println!(
            "copy readers={readers} identities={check:.0} identities_cold={cold:.0} score={score:.0}"
        );
    }
}
