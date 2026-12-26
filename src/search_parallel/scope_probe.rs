//! Offline, generated hybrid search workload. No model or external store.
use super::*;
use crate::metrics::search_phases;

struct Generated;
impl crate::EmbeddingProvider for Generated {
    fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0; self.dimension()])
    }
    fn dimension(&self) -> usize {
        96
    }
}

fn populate(store: &mut Store, named: usize) -> Vec<String> {
    populate_root(store, named, 12000)
}

fn populate_root(store: &mut Store, named: usize, root: usize) -> Vec<String> {
    use crate::EmbeddingProvider;
    let mut graphs = vec![ROOT.to_owned()];
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let tx = store.latest_tx_id().unwrap();
    let bytes = crate::vector::f32_slice_to_bytes(&Generated.embed_text("").unwrap());
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .conn
        .execute("UPDATE vectors SET embedding=?1", [&bytes])
        .unwrap();
    for i in 0..=named {
        let (g, count) = if i == 0 {
            (0, root)
        } else {
            let iri = format!("urn:plane:{i}");
            let id = store.graph_create(&iri).unwrap();
            graphs.push(iri);
            (id, [12, 48, 120, 240][i % 4])
        };
        let count = i64::try_from(count).expect("fixture row count fits in i64");
        let first: i64 = store
            .conn
            .query_row("SELECT max(id)+1 FROM terms", [], |r| r.get(0))
            .unwrap();
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x+1<?1)
             INSERT INTO terms(id,iri) SELECT ?2+x,'urn:sample:' || (?2+x) FROM n",
                rusqlite::params![count, first],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors SELECT id,'generated',?2,?3,NULL FROM terms WHERE id>=?1",
                rusqlite::params![first, bytes, AT],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
             SELECT id,?2,CASE WHEN id%10=0 THEN ?3 ELSE ?4 END,?5,?6,?7,1 FROM terms WHERE id>=?1",
                rusqlite::params![
                    first,
                    label,
                    crate::Value::Str("dinosaur names".into()).to_bytes(),
                    crate::Value::Str("other text".into()).to_bytes(),
                    g,
                    tx,
                    AT
                ],
            )
            .unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
    graphs
}

fn sample(store: &Store, input: &Value, expected: &mut Option<Value>) -> [f64; 8] {
    let start = std::time::Instant::now();
    let (out, [embed, vector, keyword, rank, load, _]) = search_phases::run(true, || {
        let out = crate::tool_search(store, input).unwrap();
        (out, search_phases::sample_ms())
    });
    let wall = start.elapsed().as_secs_f64() * 1000.;
    let scope = &out["search_scope"];
    assert_eq!(scope["partial"], false, "{scope}");
    assert_eq!(scope["searched"], input["graphs"].as_array().unwrap().len());
    assert_eq!(out["ranking"], "hybrid");
    assert_eq!(
        &out["results"],
        expected.get_or_insert_with(|| out["results"].clone())
    );
    let sum = |name: &str| {
        scope["shards"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["phase_ms"][name].as_f64())
            .sum()
    };
    [
        wall,
        embed,
        sum("reader_acquisition"),
        sum("graph_membership"),
        vector,
        keyword,
        rank,
        load,
    ]
}

#[test]
#[ignore = "generated multi-graph timing probe"]
fn graph_scope_phase_probe() {
    let (dir, mut store) = fixture();
    let graphs = populate(&mut store, 76);
    drop(store);
    for size in [1, 10, 45, 77] {
        let input = json!({"query":"dinosaur names","graphs":graphs[..size],"limit":10,"explain":true,"verbose":true});
        let mut expected = None;
        let mut cold = Vec::new();
        let mut warm = Vec::new();
        for run in 0..20 {
            let path = dir.path().join(format!("copy-{size}-{run}.db"));
            std::fs::copy(dir.path().join("main.db"), &path).unwrap();
            let mut reader = Store::open_read_only(path.to_str().unwrap()).unwrap();
            reader.set_embedding_provider(Arc::new(Generated));
            reader.search_config_mut().shard_timeout_ms = 3000;
            cold.push(sample(&reader, &input, &mut expected));
            if run == 19 {
                for _ in 0..20 {
                    warm.push(sample(&reader, &input, &mut expected));
                }
            }
            drop(reader);
            std::fs::remove_file(path).unwrap();
        }
        if size == 1 {
            println!("root={}", expected.unwrap());
        }
        for (kind, mut rows) in [("cold", cold), ("warm", warm)] {
            print!(
                "{size} {kind} wall/embed/reader/membership/vector/keyword/ranking/hydration ms p50:p95"
            );
            for col in 0..8 {
                rows.sort_by(|a, b| a[col].total_cmp(&b[col]));
                print!(" {:.3}:{:.3}", rows[9][col], rows[18][col]);
            }
            println!();
        }
    }
}

fn quota_reader(graphs: usize, slots: usize) -> (tempfile::TempDir, Store) {
    quota_reader_root(graphs, slots, 12000)
}

fn quota_reader_root(graphs: usize, slots: usize, root: usize) -> (tempfile::TempDir, Store) {
    let (dir, mut store) = fixture();
    // The fixture already contains ROOT and one named graph.
    populate_root(&mut store, graphs - 2, root);
    drop(store);
    let path = dir.path().join("main.db");
    let mut reader = Store::open_read_only(path.to_str().unwrap()).unwrap();
    reader.set_embedding_provider(Arc::new(Generated));
    reader.search_config_mut().named_graphs = true;
    reader.search_config_mut().max_search_shards = slots;
    (dir, reader)
}

fn quota_search(reader: &Store, mode: &str, graphs: usize) -> Value {
    let input =
        json!({"query":"dinosaur names","mode":mode,"all_graphs":true,"limit":10,"verbose":true});
    let start = std::time::Instant::now();
    let guard = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(3000)));
    let response = crate::tool_search(reader, &input);
    let ms = start.elapsed().as_secs_f64() * 1000.;
    drop(guard);
    match response {
        Ok(out) => {
            let scope = &out["search_scope"];
            let shards = scope["shards"].as_array().unwrap();
            assert_eq!(shards.len(), graphs);
            let mut counts = BTreeMap::new();
            for shard in shards {
                *counts.entry(shard["status"].as_str().unwrap()).or_insert(0) += 1;
            }
            assert_eq!(scope["searched"], counts["complete"]);
            json!({"ms":ms,"counts":counts,"results":out["results"],"partial":scope["partial"],
                "bounded":out.get("keyword_bound").is_some()})
        }
        Err(Error::RequestTimeout { .. }) => json!({"ms":ms,"request_timeout":true}),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn quota_fixture_covers_all_graphs() {
    let (_dir, reader) = quota_reader(6, 2);
    for mode in ["keyword", "hybrid"] {
        let row = quota_search(&reader, mode, 6);
        assert_eq!(row["counts"]["complete"], 6);
        assert_eq!(row["partial"], false);
        assert_eq!(row["results"].as_array().unwrap().len(), 10);
    }
}

fn counters(group: &std::path::Path) -> [u64; 4] {
    let stat = std::fs::read_to_string(group.join("cpu.stat")).unwrap();
    ["usage_usec", "nr_periods", "nr_throttled", "throttled_usec"].map(|key| {
        stat.lines()
            .filter_map(|l| l.split_once(' '))
            .find(|(k, _)| *k == key)
            .unwrap()
            .1
            .parse()
            .unwrap()
    })
}

/// This process's cgroup and its limit, which must be exactly eight cores.
fn eight_core_group() -> (std::path::PathBuf, String) {
    let membership = std::fs::read_to_string("/proc/self/cgroup").unwrap();
    let path = membership
        .lines()
        .find_map(|l| l.strip_prefix("0::/"))
        .unwrap();
    let group = std::path::Path::new("/sys/fs/cgroup").join(path);
    let quota = std::fs::read_to_string(group.join("cpu.max")).unwrap();
    assert_eq!(quota.trim(), "800000 100000");
    (group, quota.trim().to_owned())
}

fn param(key: &str) -> usize {
    std::env::var(key).unwrap().parse().unwrap()
}

fn load_average() -> f64 {
    let load = std::fs::read_to_string("/proc/loadavg").unwrap();
    load.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
#[ignore = "requires a dedicated eight-core cgroup and the matrix driver"]
fn graph_scope_quota_probe() {
    let (group, quota) = eight_core_group();
    let graphs = param("PROBE_GRAPHS");
    let mode = std::env::var("PROBE_MODE").unwrap();
    let (_dir, reader) = quota_reader(graphs, param("PROBE_SLOTS"));
    use std::sync::atomic::AtomicBool;
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Relaxed);
        }
    }
    let running = AtomicBool::new(true);
    use std::sync::atomic::Ordering;
    std::thread::scope(|scope| {
        for _ in 0..param("PROBE_LOAD") {
            scope.spawn(|| {
                while running.load(Ordering::Relaxed) {
                    let start = std::time::Instant::now();
                    while start.elapsed() < Duration::from_micros(7500) {
                        std::hint::spin_loop();
                    }
                    std::thread::sleep(Duration::from_micros(2500));
                }
            });
        }
        let _stop = Stop(&running);
        std::thread::sleep(Duration::from_millis(200));
        for run in 0..=5 {
            let load = load_average();
            let before = counters(&group);
            let mut row = quota_search(&reader, &mode, graphs);
            let after = counters(&group);
            row["cpu"] = json!((0..4).map(|i| after[i] - before[i]).collect::<Vec<_>>());
            row["quota"] = json!(quota);
            row["load"] = json!(load);
            row["cache"] = json!(if run == 0 { "cold" } else { "warm" });
            println!("SAMPLE {row}");
        }
    });
}

/// Wait until no worker of an earlier request still holds a reader.
fn settle(reader: &Store) -> f64 {
    let start = std::time::Instant::now();
    while reader
        .search_readers
        .borrow()
        .values()
        .any(|r| Arc::strong_count(r) > 1)
    {
        assert!(start.elapsed() < Duration::from_secs(30), "worker stuck");
        std::thread::sleep(Duration::from_millis(1));
    }
    start.elapsed().as_secs_f64() * 1000.
}

/// Commit before the first attachment and then after every `every` of them.
/// Zero never commits, one commits once. All cases take the same turns, so
/// serializing attachments cannot favor the control.
fn fallback_row(reader: &Store, graphs: usize, every: usize, cpu: impl Fn() -> [u64; 4]) -> Value {
    use crate::lexical::shared::{counts, gate};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = reader.conn.path().unwrap().to_owned();
    let writer = Store::open(&path).unwrap();
    let commits = Arc::new(AtomicUsize::new(0));
    let made = commits.clone();
    let gate = gate::install(&path, move |point| {
        let gate::Point::BeforePin(decided) = point else {
            return;
        };
        let due = match every {
            0 => false,
            1 => decided == 0,
            n => decided.is_multiple_of(n),
        };
        if due {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            writer.intern(&format!("urn:commit:{n}")).unwrap();
            made.fetch_add(1, Ordering::Relaxed);
        }
    });
    counts::reset(&path);
    let before = cpu();
    let (mut row, phases, settled) = search_phases::run(true, || {
        let row = quota_search(reader, "keyword", graphs);
        // Timed-out workers still belong to this request's cost.
        let settled = settle(reader);
        (row, search_phases::sample_ms(), settled)
    });
    let after = cpu();
    let [independent, shared] = counts::finish(&path);
    let [eligible, attached] = gate.counts();
    row["cpu"] = json!((0..4).map(|i| after[i] - before[i]).collect::<Vec<_>>());
    row["keyword_ms"] = json!(phases[2]);
    row["ranking_ms"] = json!(phases[3]);
    row["settle_ms"] = json!(settled);
    row["commits"] = json!(commits.load(Ordering::Relaxed));
    row["eligible"] = json!(eligible);
    row["attached"] = json!(attached);
    row["independent"] = json!(independent);
    row["shared"] = json!(shared);
    row
}

#[test]
fn fallback_rows_separate_the_control_from_each_exposure() {
    let (_dir, reader) = quota_reader(6, 2);
    let mut control = None;
    for (every, commits, shared) in [(0, 0, 1), (1, 1, 1), (3, 2, 2)] {
        let row = fallback_row(&reader, 6, every, || [0; 4]);
        assert_eq!(row["partial"], false, "{row}");
        assert_eq!(row["bounded"], false);
        assert_eq!(row["commits"], commits);
        assert_eq!(row["eligible"], 6);
        assert_eq!(row["attached"], 6 - commits);
        assert_eq!(row["independent"], commits);
        assert_eq!(row["shared"], shared);
        assert_eq!(
            &row["results"],
            control.get_or_insert_with(|| row["results"].clone())
        );
    }
}

#[test]
#[ignore = "requires a dedicated eight-core cgroup and graph-fallback.py"]
fn graph_fallback_quota_probe() {
    let (group, quota) = eight_core_group();
    let (graphs, every) = (param("PROBE_GRAPHS"), param("PROBE_COMMIT_EVERY"));
    let (_dir, mut reader) = quota_reader_root(graphs, param("PROBE_SLOTS"), param("PROBE_ROOT"));
    // The default keeps a fifth of the request budget back. Give the graphs all of it.
    reader.search_config_mut().shard_timeout_ms = 3000;
    for run in 0..=5 {
        let load = load_average();
        let mut row = fallback_row(&reader, graphs, every, || counters(&group));
        row["quota"] = json!(quota);
        row["load"] = json!(load);
        row["cache"] = json!(if run == 0 { "cold" } else { "warm" });
        println!("SAMPLE {row}");
    }
}
