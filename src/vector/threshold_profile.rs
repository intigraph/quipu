//! Entity resolution's vector phase on a file of the size the server holds:
//! where one search spends its time, and what a minimum score saves.
//! `QUIPU_VECTOR_BENCH_SIZES` sets the vector counts. Uses synthetic data only.
use std::time::Instant;

use super::{Shape, centers, fixture, ms, percentiles, queries, sizes};
use crate::Store;
use crate::vector::KnowledgeVectorStore;
use crate::vector::current_cache::SCORE_THREADS;
use crate::vector::threshold::at_least;

const MOVED: &str = "urn:bench:g";
const THRESHOLD: f64 = 0.92;

/// Process CPU time in milliseconds, in the kernel's 10 ms ticks.
fn cpu_ms() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat[stat.rfind(')').unwrap()..].split(' ').collect();
    (fields[12].parse::<f64>().unwrap() + fields[13].parse::<f64>().unwrap()) * 10.0
}

/// The fixture as a file with label-sized texts, opened as a reader opens it.
fn reader(rows: usize, centers: &[Vec<f32>], dir: &std::path::Path) -> Store {
    let path = dir.join(format!("{rows}.db"));
    let shape = Shape {
        rows,
        root_fraction: 0.5,
        clustered: false,
    };
    let source = fixture(&shape, centers);
    source
        .conn
        .execute_batch("UPDATE vectors SET text = text || hex(zeroblob(150))")
        .unwrap();
    source
        .conn
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    Store::open_read_only(path.to_str().unwrap()).unwrap()
}

/// One search as resolution ran it, piece by piece.
#[test]
#[ignore = "explicit offline release benchmark on synthetic production-shaped data"]
fn resolution_vector_phase_split() {
    let centers = centers();
    let dir = tempfile::tempdir().unwrap();
    for rows in sizes() {
        let mut store = reader(rows, &centers, dir.path());
        store.search_config_mut().moved_graphs = vec![MOVED.to_owned()].into();
        let frozen = crate::moved_graphs::Frozen::of(&store).unwrap().unwrap();
        let queries = queries(&centers);
        assert!(store.cached_current_scores(&queries[0]).unwrap().is_some());
        for top_k in [10, 1000] {
            let limit = top_k * 3;
            let mut phase: [Vec<f64>; 6] = std::array::from_fn(|_| Vec::new());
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
                let kept: Vec<_> = scored
                    .iter()
                    .filter(|(id, _)| !frozen.holds_only(&store, *id, None).unwrap())
                    .take(limit)
                    .copied()
                    .collect();
                phase[3].push(ms(start));
                let start = Instant::now();
                let _ = store.fetch_vector_matches(kept, None).unwrap();
                phase[4].push(ms(start));
                let start = Instant::now();
                let _ = store
                    .vector_search_where(query, limit, None, &mut |id| {
                        Ok(!frozen.holds_only(&store, id, None)?)
                    })
                    .unwrap();
                phase[5].push(ms(start));
            }
            let names = [
                "identities",
                "identities+score",
                "sort",
                "keep",
                "text",
                "total",
            ];
            let report: Vec<String> = names
                .iter()
                .zip(phase.iter_mut())
                .map(|(name, samples)| {
                    let (p50, p95) = percentiles(samples);
                    format!("{name}={p50:.1}/{p95:.1}")
                })
                .collect();
            println!(
                "rows={rows} top_k={top_k} samples={} ms_p50/p95: {}",
                queries.len(),
                report.join(" ")
            );
        }
    }
}

/// The vector phase before and after the minimum score moved into the search,
/// alternating per query in one process. `cpu` is the mean per search over all
/// threads; the medians are wall time. `QUIPU_VECTOR_BENCH_CALLS` distinct
/// calls (default 3) repeat; the first pass over them warms the file's pages
/// and is not counted. With 24 of them, each search reads new rows.
#[test]
#[ignore = "explicit offline release benchmark on synthetic production-shaped data"]
fn resolution_vector_phase_before_and_after() {
    let distinct = std::env::var("QUIPU_VECTOR_BENCH_CALLS").map_or(3, |n| n.parse().unwrap());
    let centers = centers();
    let dir = tempfile::tempdir().unwrap();
    for rows in sizes() {
        let mut store = reader(rows, &centers, dir.path());
        let mut queries = queries(&centers);
        // Every other query is a stored vector, so it has a match.
        for (n, query) in queries.iter_mut().enumerate().step_by(2) {
            let id = 10_000_000 + i64::try_from(n * rows / 24).unwrap();
            let blob: Vec<u8> = store
                .conn
                .query_row(
                    "SELECT embedding FROM vectors WHERE entity_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            *query = crate::vector::bytes_to_f32_slice(&blob);
        }
        let refs: Vec<&[f32]> = queries.iter().map(Vec::as_slice).collect();
        assert!(store.cached_current_scores(&queries[0]).unwrap().is_some());
        for path in ["single", "single_moved", "episode_of_8"] {
            store.search_config_mut().moved_graphs = if path == "single_moved" {
                vec![MOVED.to_owned()].into()
            } else {
                Vec::new().into()
            };
            let frozen = crate::moved_graphs::Frozen::of(&store).unwrap();
            let per_call = if path == "episode_of_8" { 8 } else { 1 };
            for (top_k, threshold) in [(10, THRESHOLD), (1000, THRESHOLD), (1000, 0.0)] {
                if threshold == 0.0 && path != "single" {
                    continue;
                }
                let limit = top_k * 3;
                let mut wall: [Vec<f64>; 2] = Default::default();
                let mut cpu = [0.0; 2];
                let mut found = 0;
                let calls: Vec<_> = refs.chunks(per_call).take(distinct).collect();
                let warming = if distinct < 24 { calls.len() } else { 0 };
                for (round, call) in calls.iter().cycle().take(warming + 24).enumerate() {
                    let counted = round >= warming;
                    let mut answers: [Vec<Vec<(i64, f64)>>; 2] = Default::default();
                    for arm in [round % 2, 1 - round % 2] {
                        let mut keep =
                            |id| Ok(!frozen.as_ref().unwrap().holds_only(&store, id, None)?);
                        let filter: Option<&mut dyn FnMut(i64) -> crate::Result<bool>> =
                            frozen.is_some().then_some(&mut keep as _);
                        // A batch was ranked on the calling thread before.
                        let serial = arm == 0 && per_call > 1;
                        SCORE_THREADS.with(|c| c.set(serial.then_some(1)));
                        let (cpu_start, start) = (cpu_ms(), Instant::now());
                        answers[arm] = match (arm, per_call) {
                            (0, 1) => {
                                let matches = match filter {
                                    Some(keep) => {
                                        store.vector_search_where(call[0], limit, None, keep)
                                    }
                                    None => store.vector_search(call[0], limit, None),
                                };
                                vec![at_least(&matches.unwrap(), threshold)]
                            }
                            (0, _) => store
                                .vector_search_batch(call, limit, None)
                                .unwrap()
                                .iter()
                                .map(|matches| at_least(matches, threshold))
                                .collect(),
                            (_, 1) => vec![
                                store
                                    .vector_scores_at_least(call[0], limit, threshold, filter)
                                    .unwrap(),
                            ],
                            _ => store
                                .vector_scores_at_least_batch(call, limit, threshold)
                                .unwrap(),
                        };
                        if counted {
                            wall[arm].push(ms(start));
                            cpu[arm] += cpu_ms() - cpu_start;
                        }
                    }
                    assert_eq!(answers[0], answers[1], "both arms must answer alike");
                    if counted {
                        found += answers[0].iter().map(Vec::len).sum::<usize>();
                    }
                }
                let calls = wall[0].len();
                for (arm, label) in ["before", "after"].iter().enumerate() {
                    let (p50, p95) = percentiles(&mut wall[arm]);
                    println!(
                        "rows={rows} path={path} top_k={top_k} threshold={threshold} arm={label} \
                         wall_p50/p95_ms={p50:.1}/{p95:.1} cpu_mean_ms={:.0} calls={calls} found={found}",
                        cpu[arm] / calls as f64
                    );
                }
            }
        }
    }
}
