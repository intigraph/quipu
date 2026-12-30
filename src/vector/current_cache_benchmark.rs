//! Explicit offline baseline/candidate/control probe; never opens a live store.
//! An optional `QUIPU_VECTOR_BENCH_DB` must name a private restored, migrated copy.
//! Without it, `QUIPU_VECTOR_BENCH_ROWS` selects a synthetic fixture (default 20k).
use std::time::Instant;

use crate::Store;
use crate::vector::{KnowledgeVectorStore, VectorMatch, f32_slice_to_bytes};

fn signature(rows: &[VectorMatch]) -> Vec<(i64, u64, &str)> {
    rows.iter()
        .map(|r| (r.entity_id, r.score.to_bits(), r.text.as_str()))
        .collect()
}

fn score_bits(rows: &[(i64, f64)]) -> Vec<(i64, u64)> {
    let mut bits: Vec<_> = rows
        .iter()
        .map(|(id, score)| (*id, score.to_bits()))
        .collect();
    bits.sort_unstable();
    bits
}

fn percentiles(samples: &mut [f64]) -> (f64, f64) {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    (samples[n / 2], samples[(n * 95).div_ceil(100) - 1])
}

fn rss_kib() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
}

#[test]
#[ignore = "explicit offline release benchmark; optional private restored-copy path"]
fn baseline_candidate_control() {
    let compact = std::env::var("QUIPU_VECTOR_BENCH_COMPACT").is_ok_and(|v| v == "true");
    let mut store = if let Ok(path) = std::env::var("QUIPU_VECTOR_BENCH_DB") {
        println!("fixture=restored_read_only");
        Store::open_read_only(&path).unwrap()
    } else {
        let rows = std::env::var("QUIPU_VECTOR_BENCH_ROWS")
            .ok()
            .map_or(20_000, |n| n.parse::<usize>().unwrap());
        assert!((1..=500_000).contains(&rows));
        println!("fixture=synthetic");
        let store = Store::open_in_memory().unwrap();
        store.conn.execute_batch("BEGIN").unwrap();
        for id in 0..rows {
            let embedding: Vec<f32> = (0..384)
                .map(|d| ((id * 17 + d * 3) as f32 * 0.01).sin())
                .collect();
            store.conn.execute(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from) VALUES(?1,'fixture',?2,'2026-01-01')",
                rusqlite::params![id as i64, f32_slice_to_bytes(&embedding)],
            ).unwrap();
        }
        store.conn.execute_batch("COMMIT").unwrap();
        if compact {
            store.ensure_compact_vectors().unwrap();
        }
        store
    };
    store.search_config_mut().compact_vectors = compact;
    assert!(!compact || store.compact_vectors_installed().unwrap());
    let scan_sql = if compact {
        crate::vector::compact::SCAN_SQL
    } else {
        "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL"
    };
    println!("compact={compact}");
    let rows = store.vector_count().unwrap();
    let blob: Vec<u8> = store
        .conn
        .query_row(
            "SELECT embedding FROM vectors WHERE valid_to IS NULL ORDER BY rowid LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let dims = blob.len() / 4;
    let queries = [
        crate::vector::bytes_to_f32_slice(&blob),
        (0..dims).map(|d| (d as f32 * 0.07).cos()).collect(),
    ];
    let rss_before = rss_kib();
    let start = Instant::now();
    assert!(
        store.cached_current_scores(&queries[0]).unwrap().is_some(),
        "the restored copy needs the complete invalidation schema"
    );
    println!(
        "rows={rows} dims={dims} cold_copy_and_scan_ms={:.3} rss_before_kib={rss_before:?} rss_with_copy_kib={:?}",
        start.elapsed().as_secs_f64() * 1000.0,
        rss_kib()
    );
    let mut scans: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
    let mut totals: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
    for query in &queries {
        store.search_config_mut().shared_vector_copy = false;
        let expected = store.vector_search(query, 10, None).unwrap();
        let expected_scores = store.score_vector_rows(scan_sql, query, None).unwrap();
        for round in 0..9 {
            for offset in 0..3 {
                let arm = (round + offset) % 3;
                store.search_config_mut().shared_vector_copy = arm == 1;
                let start = Instant::now();
                let scores = if arm == 1 {
                    store.cached_current_scores(query).unwrap().unwrap()
                } else {
                    store.score_vector_rows(scan_sql, query, None).unwrap()
                };
                scans[arm].push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(score_bits(&scores), score_bits(&expected_scores));
                let start = Instant::now();
                let result = store.vector_search(query, 10, None).unwrap();
                totals[arm].push(start.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(signature(&result), signature(&expected));
            }
        }
    }
    for (arm, label) in ["baseline", "candidate", "control"].iter().enumerate() {
        println!(
            "arm={label} scan_p50_p95_ms={:?} vector_total_p50_p95_ms={:?} samples={} parity=bit_exact",
            percentiles(&mut scans[arm]),
            percentiles(&mut totals[arm]),
            totals[arm].len()
        );
    }
    println!(
        "scope=vector_only concurrency=1 endpoint_and_other_search_phases=unmeasured rss_final_kib={:?}",
        rss_kib()
    );
}

/// Episode resolution's batched search, `SQLite` scan against the shared copy.
/// `QUIPU_VECTOR_BENCH_QUERIES` sets the episode's node count (default 20).
#[test]
#[ignore = "explicit offline release benchmark; optional private restored-copy path"]
fn batch_scan_against_shared_copy() {
    let mut store = if let Ok(path) = std::env::var("QUIPU_VECTOR_BENCH_DB") {
        Store::open_read_only(&path).unwrap()
    } else {
        let rows = std::env::var("QUIPU_VECTOR_BENCH_ROWS")
            .ok()
            .map_or(20_000, |n| n.parse::<usize>().unwrap());
        let store = Store::open_in_memory().unwrap();
        store.conn.execute_batch("BEGIN").unwrap();
        for id in 0..rows {
            let embedding: Vec<f32> = (0..384)
                .map(|d| ((id * 17 + d * 3) as f32 * 0.01).sin())
                .collect();
            store.conn.execute(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from) VALUES(?1,'fixture',?2,'2026-01-01')",
                rusqlite::params![id as i64, f32_slice_to_bytes(&embedding)],
            ).unwrap();
        }
        store.conn.execute_batch("COMMIT").unwrap();
        store
    };
    let count = std::env::var("QUIPU_VECTOR_BENCH_QUERIES")
        .ok()
        .map_or(20, |n| n.parse::<usize>().unwrap());
    let queries: Vec<Vec<f32>> = (0..count)
        .map(|q| {
            (0..384)
                .map(|d| ((q * 31 + d) as f32 * 0.013).cos())
                .collect()
        })
        .collect();
    let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
    let start = Instant::now();
    assert!(
        store
            .cached_current_tops(&refs, 30, None)
            .unwrap()
            .is_some()
    );
    println!(
        "rows={} queries={count} cold_copy_and_batch_ms={:.3}",
        store.vector_count().unwrap(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    let mut samples: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
    let mut expected = None;
    for round in 0..10 {
        for offset in 0..2 {
            let arm = (round + offset) % 2;
            store.search_config_mut().shared_vector_copy = arm == 1;
            let start = Instant::now();
            let batch = store.vector_search_batch(&refs, 30, None).unwrap();
            samples[arm].push(start.elapsed().as_secs_f64() * 1000.0);
            let got: Vec<Vec<_>> = batch.iter().map(|rows| signature(rows)).collect();
            let got = format!("{got:?}");
            assert_eq!(expected.get_or_insert_with(|| got.clone()), &got);
        }
    }
    for (arm, label) in ["sqlite_scan", "shared_copy"].iter().enumerate() {
        println!(
            "arm={label} batch_p50_p95_ms={:?} samples={} parity=bit_exact",
            percentiles(&mut samples[arm]),
            samples[arm].len()
        );
    }
}
