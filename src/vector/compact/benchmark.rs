//! Explicitly invoked benchmarks for the compact vector mirror.
//!
//! `snapshot_scan_before_after_control` measures the current-only scan phase on
//! a real store, opened read-only and immutable. The mirror is built in a
//! separate scratch file and ATTACHed, so the source is never written:
//!
//! ```text
//! QUIPU_COMPACT_BENCH_DB=/path/quipu.db \
//! QUIPU_COMPACT_BENCH_MIRROR=/scratch/mirror.db \
//! cargo test --release --lib vector::compact::benchmark -- --ignored --nocapture
//! ```
//!
//! Arms, rotated every round: `before` is the served scan SQL over `vectors`,
//! `after` is [`super::SCAN_SQL`] over the mirror, `control` repeats `before`
//! to show the noise floor. Each arm scores every row with the production
//! byte scorer. Parity compares the full rankings of both scans.

use std::time::Instant;

use rusqlite::{Connection, OpenFlags};

use super::{SCAN_SQL, TABLE_SQL, rank};
use crate::vector::KnowledgeVectorStore as _;
use crate::vector::scoring::cosine_bytes;
use crate::vector::squared_norm;

const LEGACY_SQL: &str = "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL";

fn scan(conn: &Connection, sql: &str, query: &[f32]) -> Vec<(i64, f64)> {
    let norm = squared_norm(query).sqrt();
    let mut stmt = conn.prepare(sql).unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut scored = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        let blob = row.get_ref(1).unwrap().as_blob().unwrap();
        scored.push((row.get(0).unwrap(), cosine_bytes(query, blob, norm)));
    }
    scored
}

/// Legacy ranking: stable sort by score, ties in scan order.
fn legacy_rank(mut scored: Vec<(i64, f64)>) -> Vec<(i64, f64)> {
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    }
}

#[test]
#[ignore = "needs QUIPU_COMPACT_BENCH_DB and QUIPU_COMPACT_BENCH_MIRROR; run in release mode"]
fn snapshot_scan_before_after_control() {
    let source = std::env::var("QUIPU_COMPACT_BENCH_DB").expect("QUIPU_COMPACT_BENCH_DB");
    let mirror = std::env::var("QUIPU_COMPACT_BENCH_MIRROR").expect("QUIPU_COMPACT_BENCH_MIRROR");
    let rounds: usize = std::env::var("QUIPU_COMPACT_BENCH_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9);
    let conn = Connection::open_with_flags(
        format!("file:{source}?mode=ro&immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .unwrap();
    conn.execute(
        "ATTACH DATABASE ?1 AS mirror",
        [format!("file:{mirror}?mode=rwc")],
    )
    .unwrap();
    let built: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM mirror.sqlite_master WHERE name = 'vectors_current'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    if built == 0 {
        let start = Instant::now();
        conn.execute_batch(&TABLE_SQL.replace("vectors_current (", "mirror.vectors_current ("))
            .unwrap();
        conn.execute_batch(
            "INSERT INTO mirror.vectors_current (entity_id, valid_from, embedding) \
             SELECT entity_id, valid_from, embedding FROM main.vectors \
             WHERE valid_to IS NULL ORDER BY entity_id, valid_from",
        )
        .unwrap();
        println!("mirror_build_s={:.1}", start.elapsed().as_secs_f64());
    }
    let pages = |schema: &str| -> i64 {
        conn.query_row(&format!("PRAGMA {schema}.page_count"), [], |r| r.get(0))
            .unwrap()
    };
    let (current, mirrored): (i64, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM main.vectors WHERE valid_to IS NULL), \
                    (SELECT COUNT(*) FROM mirror.vectors_current)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM main.vectors", [], |r| r.get(0))
        .unwrap();
    assert_eq!(current, mirrored, "the mirror must hold every current row");
    let plan: String = conn
        .query_row(&format!("EXPLAIN QUERY PLAN {LEGACY_SQL}"), [], |r| {
            r.get(3)
        })
        .unwrap();
    println!(
        "shape rows_total={total} rows_current={current} mirror_pages={} source_pages={} legacy_plan={plan:?}",
        pages("mirror"),
        pages("main")
    );

    // Queries: stored embeddings at fixed id quantiles, so the probes are real
    // vectors from the same space, plus one synthetic direction.
    let mut queries: Vec<Vec<f32>> = Vec::new();
    for quantile in [0.1, 0.3, 0.5, 0.7, 0.9] {
        let offset = ((mirrored as f64) * quantile) as i64;
        let blob: Vec<u8> = conn
            .query_row(
                "SELECT embedding FROM mirror.vectors_current ORDER BY entity_id LIMIT 1 OFFSET ?1",
                [offset],
                |r| r.get(0),
            )
            .unwrap();
        queries.push(crate::vector::bytes_to_f32_slice(&blob));
    }
    let dims = queries[0].len();
    queries.push((0..dims).map(|i| (i as f32 * 0.07).cos()).collect());

    // Parity on full rankings, every query.
    for (index, query) in queries.iter().enumerate() {
        let legacy = legacy_rank(scan(&conn, LEGACY_SQL, query));
        let mut compact = scan(&conn, SCAN_SQL, query);
        rank(&mut compact);
        let bits = |r: &[(i64, f64)]| r.iter().map(|x| x.1.to_bits()).collect::<Vec<_>>();
        assert_eq!(
            bits(&legacy),
            bits(&compact),
            "query {index}: score sequence"
        );
        let mut canonical = legacy.clone();
        rank(&mut canonical);
        assert_eq!(canonical, compact, "query {index}: canonical ranking");
        let moved = legacy
            .iter()
            .zip(&compact)
            .filter(|(a, b)| a.0 != b.0)
            .count();
        let top = |r: &[(i64, f64)], k: usize| r.iter().take(k).map(|x| x.0).collect::<Vec<_>>();
        println!(
            "parity query={index} rows={} score_bits_identical=true canonical_identical=true \
             tie_positions_reordered={moved} top10_identical={} top100_identical={}",
            legacy.len(),
            top(&legacy, 10) == top(&compact, 10),
            top(&legacy, 100) == top(&compact, 100),
        );
    }

    // Timing: warm both, then rotate arm order each round.
    let arms = ["before", "after", "control"];
    for arm in arms {
        let _ = scan(
            &conn,
            if arm == "after" { SCAN_SQL } else { LEGACY_SQL },
            &queries[0],
        );
    }
    let mut samples: [Vec<f64>; 3] = Default::default();
    for round in 0..rounds {
        for step in 0..3 {
            let arm = (round + step) % 3;
            let query = &queries[round % queries.len()];
            let sql = if arm == 1 { SCAN_SQL } else { LEGACY_SQL };
            let start = Instant::now();
            let scored = scan(&conn, sql, query);
            samples[arm].push(start.elapsed().as_secs_f64());
            assert_eq!(scored.len() as i64, current);
        }
    }
    for (arm, values) in arms.iter().zip(samples.iter_mut()) {
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(0.0, f64::max);
        println!(
            "timing arm={arm} rounds={rounds} median_s={:.3} min_s={min:.3} max_s={max:.3}",
            median(values)
        );
    }
}

/// The write side of the trade: current-embedding writes with and without the
/// mirror installed, on the same in-memory shape (384 dims).
#[test]
#[ignore = "offline write-cost benchmark; invoke explicitly in release mode"]
fn embedding_write_cost_with_and_without_mirror() {
    let rows = 20_000_i64;
    let mut seconds = Vec::new();
    for mirror in [false, true, false, true] {
        let store = crate::Store::open_in_memory().unwrap();
        if mirror {
            store.ensure_compact_vectors().unwrap();
        }
        let start = Instant::now();
        store.conn.execute_batch("BEGIN").unwrap();
        for id in 0..rows {
            let embedding: Vec<f32> = (0..384).map(|i| ((id + i) as f32 * 0.01).sin()).collect();
            store
                .embed_entity(id, "fixture", &embedding, "2026-01-01")
                .unwrap();
        }
        store.conn.execute_batch("COMMIT").unwrap();
        seconds.push((mirror, start.elapsed().as_secs_f64()));
    }
    println!("embedding_write_cost rows={rows} dims=384 runs={seconds:?}");
}
