//! Offline per-phase profile of the semantic vector phase on a synthetic,
//! production-shaped store. Never opens a live store and copies no data.
//!
//! `QUIPU_VECTOR_BENCH_SIZES` is a comma list of current vector counts
//! (default `50000,150000`). Each size runs several ROOT selectivities, each
//! with and without named-graph clustering, against a mixed query set.
use std::time::Instant;

use crate::Store;
use crate::vector::{KnowledgeVectorStore, f32_slice_to_bytes};

const DIMS: usize = 384;
const CLUSTERS: usize = 512;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

/// Fraction of entities with a ROOT fact; the rest live only in a named graph.
/// `clustered` puts whole topics (clusters) in named graphs, as a code or
/// tenant graph does, so a query near such a topic walks far for ROOT hits.
pub(super) struct Shape {
    pub rows: usize,
    pub root_fraction: f64,
    pub clustered: bool,
}

fn is_root(rng_bits: u64, fraction: f64) -> bool {
    (rng_bits % 10_000) as f64 / 10_000.0 < fraction
}

pub(super) fn centers() -> Vec<Vec<f32>> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    (0..CLUSTERS)
        .map(|_| (0..DIMS).map(|_| rng.unit()).collect())
        .collect()
}

pub(super) fn fixture(shape: &Shape, centers: &[Vec<f32>]) -> Store {
    let store = Store::open_in_memory().unwrap();
    let conn = &store.conn;
    conn.execute_batch("BEGIN").unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO transactions(id, timestamp) VALUES (1, '2026-01-01')",
        [],
    )
    .unwrap();
    let graph = store.intern("urn:bench:g").unwrap();
    // Named-only vector owners record their origin, as named embedding does.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS named_search_entities(entity_id INTEGER PRIMARY KEY)",
    )
    .unwrap();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut cluster_rng = Rng(0x1234_5678_9abc_def1);
    let cluster_root: Vec<bool> = (0..CLUSTERS)
        .map(|_| is_root(cluster_rng.next(), shape.root_fraction))
        .collect();
    let mut vec_stmt = conn
        .prepare(
            "INSERT INTO vectors(entity_id, text, embedding, valid_from) \
             VALUES (?1, ?2, ?3, '2026-01-01')",
        )
        .unwrap();
    let mut fact_stmt = conn
        .prepare(
            "INSERT INTO facts(e, a, v, g, tx, valid_from) VALUES (?1, ?4, ?2, ?3, 1, '2026-01-01')",
        )
        .unwrap();
    let mut origin_stmt = conn
        .prepare("INSERT INTO named_search_entities(entity_id) VALUES (?1)")
        .unwrap();
    let mut term_stmt = conn
        .prepare("INSERT INTO terms(id, iri) VALUES (?1, ?2)")
        .unwrap();
    for row in 0..shape.rows {
        let entity = i64::try_from(row).unwrap() + 10_000_000;
        let cluster = usize::try_from(rng.next()).unwrap() % CLUSTERS;
        let root = if shape.clustered {
            cluster_root[cluster]
        } else {
            is_root(rng.next(), shape.root_fraction)
        };
        let embedding: Vec<f32> = centers[cluster]
            .iter()
            .map(|c| c + 0.6 * rng.unit())
            .collect();
        term_stmt
            .execute(rusqlite::params![entity, format!("urn:bench:e{entity}")])
            .unwrap();
        vec_stmt
            .execute(rusqlite::params![
                entity,
                format!("entity {entity} in topic {cluster}"),
                f32_slice_to_bytes(&embedding)
            ])
            .unwrap();
        if !root {
            origin_stmt.execute([entity]).unwrap();
        }
        fact_stmt
            .execute(rusqlite::params![
                entity,
                format!("value {entity}"),
                if root { 0 } else { graph },
                graph
            ])
            .unwrap();
    }
    drop((vec_stmt, fact_stmt, term_stmt, origin_stmt));
    conn.execute_batch("COMMIT; ANALYZE").unwrap();
    store
}

/// A realistic mix: queries near a topic (the common case) and a few broad
/// queries that sit between topics.
pub(super) fn queries(centers: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let mut rng = Rng(0x0dd_b1a5_e5ca_1ab1);
    (0..24)
        .map(|q| {
            if q % 6 == 5 {
                let a = &centers[usize::try_from(rng.next()).unwrap() % CLUSTERS];
                let b = &centers[usize::try_from(rng.next()).unwrap() % CLUSTERS];
                a.iter().zip(b).map(|(x, y)| (x + y) / 2.0).collect()
            } else {
                let c = &centers[usize::try_from(rng.next()).unwrap() % CLUSTERS];
                c.iter().map(|x| x + 0.3 * rng.unit()).collect()
            }
        })
        .collect()
}

pub(super) fn percentiles(samples: &mut [f64]) -> (f64, f64) {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    (samples[n / 2], samples[(n * 95).div_ceil(100) - 1])
}

pub(super) fn sizes() -> Vec<usize> {
    std::env::var("QUIPU_VECTOR_BENCH_SIZES")
        .unwrap_or_else(|_| "50000,150000".into())
        .split(',')
        .map(|n| n.trim().parse().unwrap())
        .collect()
}

pub(super) const SHAPES: [(f64, bool); 6] = [
    (1.0, false),
    (0.5, false),
    (0.5, true),
    (0.1, false),
    (0.1, true),
    (0.02, true),
];

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Times each piece of the ROOT semantic vector phase separately: identity
/// check, scoring the shared copy, the sort, the ROOT membership walk and the
/// survivor metadata, then the whole `vector_search_where` call.
#[test]
#[ignore = "explicit offline release benchmark on synthetic production-shaped data"]
fn vector_phase_breakdown() {
    let centers = centers();
    let limit = 100;
    for rows in sizes() {
        for (root_fraction, clustered) in SHAPES {
            let store = fixture(
                &Shape {
                    rows,
                    root_fraction,
                    clustered,
                },
                &centers,
            );
            let queries = queries(&centers);
            assert!(store.cached_current_scores(&queries[0]).unwrap().is_some());
            let mut phase: [Vec<f64>; 6] = std::array::from_fn(|_| Vec::new());
            let mut walked = Vec::new();
            for query in &queries {
                let start = Instant::now();
                let _ = store.current_vector_identities().unwrap();
                phase[0].push(ms(start));
                let start = Instant::now();
                let mut scored = store.cached_current_scores(query).unwrap().unwrap();
                phase[1].push(ms(start));
                let start = Instant::now();
                scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                phase[2].push(ms(start));
                let start = Instant::now();
                let mut kept = Vec::new();
                let mut seen = 0usize;
                for (entity, score) in scored {
                    if kept.len() >= limit {
                        break;
                    }
                    seen += 1;
                    if !store.entity_is_named_graph_only(entity).unwrap() {
                        kept.push((entity, score));
                    }
                }
                phase[3].push(ms(start));
                walked.push(seen as f64);
                let start = Instant::now();
                let _ = store.fetch_vector_matches(kept, None).unwrap();
                phase[4].push(ms(start));
                let start = Instant::now();
                let mut keep = |e: i64| Ok(!store.entity_is_named_graph_only(e)?);
                let _ = store
                    .vector_search_where(query, limit, None, &mut keep)
                    .unwrap();
                phase[5].push(ms(start));
            }
            let labels = [
                "identities",
                "score",
                "sort",
                "root_walk",
                "metadata",
                "total",
            ];
            let report: Vec<String> = labels
                .iter()
                .zip(phase.iter_mut())
                .map(|(label, samples)| {
                    let (p50, p95) = percentiles(samples);
                    format!("{label}={p50:.1}/{p95:.1}")
                })
                .collect();
            let (w50, w95) = percentiles(&mut walked);
            println!(
                "rows={rows} root={root_fraction} clustered={clustered} walked_p50_p95={w50}/{w95} ms_p50/p95: {}",
                report.join(" ")
            );
        }
    }
}

/// The probe as it was before this change: every statement prepared per call.
fn legacy_named_graph_only(store: &Store, entity: i64) -> crate::Result<bool> {
    use rusqlite::OptionalExtension;
    let conn = &store.conn;
    let ever_root = conn
        .query_row(
            "SELECT 1 FROM facts WHERE g = 0 AND e = ?1 LIMIT 1",
            rusqlite::params![entity],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if ever_root {
        return Ok(false);
    }
    let origins: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='named_search_entities')",
        [],
        |r| r.get(0),
    )?;
    if origins
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM named_search_entities WHERE entity_id=?1)",
            rusqlite::params![entity],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(true);
    }
    Ok(conn
        .query_row(
            "SELECT 1 FROM facts WHERE e = ?1 AND g != 0 LIMIT 1",
            rusqlite::params![entity],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Same-binary A/B of the ROOT `vector_search_where` and the named-graph
/// `vector_search_among` paths. Arm `old` forces one scoring thread and the
/// per-call-prepared probe; arm `new` is the shipped code. Arms alternate per
/// query and their results must be identical.
#[test]
#[ignore = "explicit offline release benchmark on synthetic production-shaped data"]
fn vector_phase_same_binary_ab() {
    use super::score::SCORE_THREADS;
    let centers = centers();
    let limit = 100;
    for rows in sizes() {
        for (root_fraction, clustered) in SHAPES {
            let store = fixture(
                &Shape {
                    rows,
                    root_fraction,
                    clustered,
                },
                &centers,
            );
            let queries = queries(&centers);
            let members: std::collections::HashSet<i64> = store
                .conn
                .prepare("SELECT DISTINCT e FROM facts WHERE g != 0")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(store.cached_current_scores(&queries[0]).unwrap().is_some());
            // [path][arm] where path 0 = where (ROOT), 1 = among (named graph).
            let mut samples: [[Vec<f64>; 2]; 2] = Default::default();
            for (round, query) in queries.iter().chain(queries.iter()).enumerate() {
                let mut results: [Vec<String>; 2] = Default::default();
                for offset in 0..2 {
                    let arm = (round + offset) % 2;
                    SCORE_THREADS.with(|c| c.set((arm == 0).then_some(1)));
                    let mut keep = |e: i64| {
                        Ok(!if arm == 0 {
                            legacy_named_graph_only(&store, e)?
                        } else {
                            store.entity_is_named_graph_only(e)?
                        })
                    };
                    let start = Instant::now();
                    let found = store
                        .vector_search_where(query, limit, None, &mut keep)
                        .unwrap();
                    samples[0][arm].push(ms(start));
                    let mut all = |_| Ok(true);
                    let start = Instant::now();
                    let among = if members.is_empty() {
                        Vec::new()
                    } else {
                        store
                            .vector_search_among(query, limit, None, &members, &mut all)
                            .unwrap()
                    };
                    samples[1][arm].push(ms(start));
                    results[arm] = found
                        .iter()
                        .chain(&among)
                        .map(|m| format!("{}:{:x}", m.entity_id, m.score.to_bits()))
                        .collect();
                }
                SCORE_THREADS.with(|c| c.set(None));
                assert_eq!(results[0], results[1], "arms must rank identically");
            }
            for (path, label) in ["where_root", "among_named"].iter().enumerate() {
                if path == 1 && members.is_empty() {
                    continue;
                }
                let (o50, o95) = percentiles(&mut samples[path][0]);
                let (n50, n95) = percentiles(&mut samples[path][1]);
                println!(
                    "rows={rows} root={root_fraction} clustered={clustered} path={label} \
                     old_p50_p95_ms={o50:.1}/{o95:.1} new_p50_p95_ms={n50:.1}/{n95:.1} \
                     samples={} parity=bit_exact",
                    samples[path][1].len()
                );
            }
        }
    }
}

#[cfg(feature = "owl")]
#[path = "neighborhood_profile.rs"]
mod neighborhood_profile;

#[path = "threshold_profile.rs"]
mod threshold_profile;
