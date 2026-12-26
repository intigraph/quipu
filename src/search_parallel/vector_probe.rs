//! Offline five-graph semantic search timing on a generated file store.
//!
//! One large graph and four smaller ones share one `vectors` table, as on a
//! deployed store, with superseded versions and wide text between the current
//! rows. `QUIPU_FIVE_GRAPH_DB` names the file: the first run generates it
//! (`QUIPU_FIVE_GRAPH_ROWS` current rows, default 40,000) and later runs, each
//! a new process, reuse it. `QUIPU_FIVE_GRAPH_ARM=scan` turns the shared
//! in-memory copy off. Never opens a live store.
use super::*;
use std::time::Instant;

const DIMS: usize = 384;
const TOPICS: usize = 256;
/// Percent of the entities each graph owns, ROOT first.
const SHARES: [u64; 5] = [60, 22, 10, 5, 3];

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
    fn near(&mut self, center: &[f32], spread: f32) -> Vec<f32> {
        center.iter().map(|c| c + spread * self.unit()).collect()
    }
}

fn topics() -> Vec<Vec<f32>> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    (0..TOPICS)
        .map(|_| (0..DIMS).map(|_| rng.unit()).collect())
        .collect()
}

pub(super) fn generate(path: &str, rows: usize) {
    let store = Store::open(path).unwrap();
    let graphs: Vec<i64> = (0..SHARES.len())
        .map(|n| match n {
            0 => 0,
            n => store.graph_create(&format!("urn:five:{n}")).unwrap(),
        })
        .collect();
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let conn = &store.conn;
    // A disposable file: keep its pages in memory rather than spill them twice.
    conn.execute_batch(
        "PRAGMA cache_size=-2097152; PRAGMA synchronous=OFF; \
         PRAGMA temp_store=MEMORY; BEGIN",
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO transactions(id, timestamp) VALUES (1, '2026-01-01')",
        [],
    )
    .unwrap();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let topics = topics();
    let text = "generated entity text ".repeat(20);
    let mut vector = conn
        .prepare("INSERT INTO vectors(entity_id,text,embedding,valid_from,valid_to) VALUES (?1,?2,?3,?4,?5)")
        .unwrap();
    let mut term = conn
        .prepare("INSERT INTO terms(id, iri) VALUES (?1, ?2)")
        .unwrap();
    let mut fact = conn
        .prepare(
            "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES (?1,?2,?3,?4,1,'2026-01-01',1)",
        )
        .unwrap();
    for row in 0..rows {
        let entity = 10_000_000 + row as i64;
        // Another entity's superseded version lies between two current rows.
        let other = 10_000_000 + ((row * 7919) % rows) as i64;
        let topic = &topics[(rng.next() % TOPICS as u64) as usize];
        let old = crate::vector::f32_slice_to_bytes(&rng.near(topic, 0.6));
        let new = crate::vector::f32_slice_to_bytes(&rng.near(topic, 0.6));
        vector
            .execute(rusqlite::params![
                other,
                text,
                old,
                "2025-01-01",
                "2026-01-01"
            ])
            .unwrap();
        vector
            .execute(rusqlite::params![
                entity,
                text,
                new,
                "2026-01-01",
                None::<&str>
            ])
            .unwrap();
        term.execute(rusqlite::params![entity, format!("urn:five:e{entity}")])
            .unwrap();
        let mut draw = rng.next() % 100;
        let mut owner = 0;
        while draw >= SHARES[owner] {
            draw -= SHARES[owner];
            owner += 1;
        }
        let name = crate::Value::Str(format!("entity {row}")).to_bytes();
        fact.execute(rusqlite::params![entity, label, name, graphs[owner]])
            .unwrap();
    }
    drop((vector, term, fact));
    conn.execute_batch("COMMIT; ANALYZE").unwrap();
    store.ensure_compact_vectors().unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
}

/// Evict the file from the OS page cache.
fn evict(path: &str) {
    std::fs::File::open(path).unwrap().sync_all().unwrap();
    let evicted = std::process::Command::new("dd")
        .args([&format!("if={path}"), "iflag=nocache", "count=0"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    assert!(evicted, "cannot evict the fixture from the page cache");
}

fn open(path: &str) -> Store {
    let setting = |key: &str, off: &str| std::env::var(key).is_ok_and(|v| v == off);
    let mut store = Store::open_read_only(path).unwrap();
    let config = store.search_config_mut();
    config.shared_vector_copy = !setting("QUIPU_FIVE_GRAPH_ARM", "scan");
    config.compact_vectors = !setting("QUIPU_FIVE_GRAPH_COMPACT", "false");
    config.shard_timeout_ms = 120_000;
    store
}

fn roomy_caches(store: &Store) {
    let roomy = "PRAGMA cache_size=-1048576";
    store.conn.execute_batch(roomy).unwrap();
    for reader in store.search_readers.borrow().values() {
        let guard = reader.lock().unwrap();
        guard.as_ref().unwrap().conn.execute_batch(roomy).unwrap();
    }
}

fn request(embedding: &[f32], graphs: usize) -> Value {
    let names: Vec<String> = (0..graphs)
        .map(|n| match n {
            0 => ROOT.to_owned(),
            n => format!("urn:five:{n}"),
        })
        .collect();
    json!({"mode":"semantic","query":"probe","embedding":embedding,"graphs":names,
           "limit":10,"explain":true,"verbose":true})
}

/// CPU milliseconds and MiB read from disk by this process so far. Unlike
/// elapsed time, neither depends on what else the machine is doing.
fn used() -> (u64, u64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat
        .rsplit(')')
        .next()
        .unwrap()
        .split_whitespace()
        .collect();
    // utime and stime, in 10 ms ticks.
    let ticks: u64 = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    let io = std::fs::read_to_string("/proc/self/io").unwrap();
    let read = io.lines().find_map(|l| l.strip_prefix("read_bytes: "));
    (ticks * 10, read.unwrap().parse::<u64>().unwrap() >> 20)
}

/// Milliseconds, the response's rows, and each graph's phases.
fn timed(store: &Store, input: &Value) -> (f64, Value, String) {
    let start = Instant::now();
    let out = crate::tool_search(store, input).unwrap();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let scope = &out["search_scope"];
    assert_eq!(scope["partial"], false, "{scope}");
    let phases: Vec<String> = scope["shards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let phase = |name: &str| s["phase_ms"][name].as_u64().unwrap_or(0);
            format!(
                "{}:scan={},sort={},member={},meta={}",
                s["graph"].as_str().unwrap().rsplit(':').next().unwrap(),
                phase("sqlite_scan_decode_score"),
                phase("sqlite_sort"),
                phase("graph_membership"),
                phase("sqlite_metadata")
            )
        })
        .collect();
    (ms, out["results"].clone(), phases.join(" "))
}

fn summary(samples: &mut [f64]) -> String {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    format!(
        "p50={:.0} p95={:.0} max={:.0}",
        samples[n / 2],
        samples[(n * 95).div_ceil(100) - 1],
        samples[n - 1]
    )
}

fn status_kib(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|l| {
            l.strip_prefix(field)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .unwrap()
}

#[test]
#[ignore = "generated five-graph timing probe; writes a large file"]
fn five_graph_vector_probe() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let path = std::env::var("QUIPU_FIVE_GRAPH_DB").expect("QUIPU_FIVE_GRAPH_DB");
    if !std::path::Path::new(&path).exists() {
        let rows = std::env::var("QUIPU_FIVE_GRAPH_ROWS").map_or(40_000, |n| n.parse().unwrap());
        generate(&path, rows);
        println!("generated rows={rows}");
        return;
    }
    let topics = topics();
    let mut rng = Rng(0x0dd_b1a5_e5ca_1ab1);
    let queries: Vec<Vec<f32>> = (0..20)
        .map(|n| rng.near(&topics[n * 11 % TOPICS], 0.3))
        .collect();
    let mut digest = DefaultHasher::new();

    evict(&path);
    let store = open(&path);
    let before = used();
    let (ms, rows, phases) = timed(&store, &request(&queries[0], 5));
    let after = used();
    rows.to_string().hash(&mut digest);
    println!(
        "cold_process ms={ms:.0} cpu_ms={} read_mib={} {phases}",
        after.0 - before.0,
        after.1 - before.1
    );
    drop(store);
    // Any in-memory copy survives a quiet period; the file's pages may not.
    let mut store = open(&path);
    for query in &queries[1..4] {
        evict(&path);
        store = open(&path);
        let before = used();
        let (ms, _, phases) = timed(&store, &request(query, 5));
        let after = used();
        println!(
            "cold_file ms={ms:.0} cpu_ms={} read_mib={} {phases}",
            after.0 - before.0,
            after.1 - before.1
        );
    }

    for graphs in [1, 5] {
        let mut samples = Vec::new();
        let mut before = used();
        for round in 0..4 {
            // Round 0 opens the readers. Then each gets room for every page it
            // reads, so that warm stays warm on a machine short of page cache.
            if round > 0 {
                roomy_caches(&store);
            }
            if round == 2 {
                before = used();
            }
            for query in &queries {
                let (ms, rows, phases) = timed(&store, &request(query, graphs));
                rows.to_string().hash(&mut digest);
                if round > 1 {
                    samples.push(ms);
                }
                if round == 3 && query == &queries[0] {
                    println!("warm graphs={graphs} example {phases}");
                }
            }
        }
        println!(
            "warm graphs={graphs} ms {} cpu_ms_per_search={}",
            summary(&mut samples),
            (used().0 - before.0) / samples.len() as u64
        );
    }
    println!(
        "results_digest={:016x} peak_rss_mib={} rss_mib={}",
        digest.finish(),
        status_kib("VmHWM:") / 1024,
        status_kib("VmRSS:") / 1024
    );
}
