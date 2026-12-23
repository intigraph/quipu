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
            (0, 12000)
        } else {
            let iri = format!("urn:plane:{i}");
            let id = store.graph_create(&iri).unwrap();
            graphs.push(iri);
            (id, [12, 48, 120, 240][i % 4])
        };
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
    let (dir, mut store) = fixture();
    // The fixture already contains ROOT and one named graph.
    populate(&mut store, graphs - 2);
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
            json!({"ms":ms,"counts":counts,"results":out["results"],"partial":scope["partial"]})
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

#[test]
#[ignore = "requires a dedicated eight-core cgroup and the matrix driver"]
fn graph_scope_quota_probe() {
    let membership = std::fs::read_to_string("/proc/self/cgroup").unwrap();
    let path = membership
        .lines()
        .find_map(|l| l.strip_prefix("0::/"))
        .unwrap();
    let group = std::path::Path::new("/sys/fs/cgroup").join(path);
    let quota = std::fs::read_to_string(group.join("cpu.max")).unwrap();
    assert_eq!(quota.trim(), "800000 100000");
    let param = |key| std::env::var(key).unwrap().parse::<usize>().unwrap();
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
            let load = std::fs::read_to_string("/proc/loadavg").unwrap();
            let before = counters(&group);
            let mut row = quota_search(&reader, &mode, graphs);
            let after = counters(&group);
            row["cpu"] = json!((0..4).map(|i| after[i] - before[i]).collect::<Vec<_>>());
            row["quota"] = json!(quota.trim());
            row["load"] = json!(
                load.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<f64>()
                    .unwrap()
            );
            row["cache"] = json!(if run == 0 { "cold" } else { "warm" });
            println!("SAMPLE {row}");
        }
    });
}
