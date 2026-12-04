//! Disposable synthetic scale control; never opens a supplied store.
use crate::{Store, Value};
use serde_json::json;
use std::time::Instant;
use std::{cell::RefCell, time::Duration};

thread_local! {
    static SQL: RefCell<Vec<(String, Duration)>> = const { RefCell::new(Vec::new()) };
}
fn sql_profile(sql: &str, duration: Duration) {
    if duration >= Duration::from_millis(1) {
        SQL.with(|s| s.borrow_mut().push((sql.to_owned(), duration)));
    }
}

struct StubEmbedding;
impl crate::embedding::EmbeddingProvider for StubEmbedding {
    fn embed_text(&self, _: &str) -> crate::Result<Vec<f32>> {
        Ok(vec![1.; 8])
    }
    fn dimension(&self) -> usize {
        8
    }
}

const NS: &str = "https://example.org/";
const GRAPH: &str = "https://example.org/events";
const TS: &str = "2026-12-01T00:00:00Z";
const SHAPES: &str = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/> .
ex:RepoShape a sh:NodeShape ; sh:targetClass ex:Repo ;
  sh:property [ sh:path <http://www.w3.org/2000/01/rdf-schema#label> ; sh:maxCount 1 ] .
ex:EventShape a sh:NodeShape ; sh:targetClass ex:Event ;
  sh:property [ sh:path ex:repo ; sh:class ex:Repo ] .
"#;

fn episode(n: usize) -> serde_json::Value {
    let mut nodes = vec![json!({"name":"repository", "type":"Repo"})];
    nodes.extend((0..5).map(|i| json!({"name":format!("node-{n}-{i}"), "type":"Event"})));
    json!({"name":format!("delivery-{n}"), "graph":GRAPH, "nodes":nodes,
        "edges":[{"source":format!("node-{n}-0"), "target":"repository", "relation":"repo"}]})
}

// Fixture construction alone bypasses admission. Every measured write uses
// the public episode tool and ordinary validation/transaction pipeline.
fn grow(store: &mut Store, graph: i64, start: usize, end: usize) {
    let p = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let hot = store.intern(&format!("{NS}repository")).unwrap();
    let tx = store.latest_tx_id().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    let mut insert = store
        .conn
        .prepare("INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)")
        .unwrap();
    for i in start..end {
        let id = store.intern(&format!("{NS}filler-{i}")).unwrap();
        let entity = if graph != 0 && i % 10 == 0 { hot } else { id };
        insert
            .execute(rusqlite::params![
                entity,
                p,
                Value::Ref(id).to_bytes(),
                graph,
                tx,
                TS
            ])
            .unwrap();
    }
    drop(insert);
    store.conn.execute_batch("COMMIT").unwrap();
}

#[test]
#[ignore = "explicit multi-million-fact offline benchmark"]
#[allow(deprecated)] // SQLite's per-connection profile callback; fixture only.
fn small_episode_scale() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("synthetic.db").to_str().unwrap()).unwrap();
    store.set_base_ns(NS);
    store.load_shapes("scale", SHAPES, TS).unwrap();
    store.shacl_config_mut().validate_on_write = true;
    store.resolution_config_mut().enabled = false;
    store.set_embedding_provider(std::sync::Arc::new(StubEmbedding));
    store.embedding_config_mut().auto_embed = true;
    store.search_config_mut().named_graphs = true;
    store.set_defer_auto_embed(true);
    let graph = store.graph_create(GRAPH).unwrap();
    crate::tool_episode(&mut store, &episode(0)).unwrap();
    grow(&mut store, 0, 0, 1_000);
    let sizes: Vec<usize> = std::env::var("EPISODE_SCALE_SIZES")
        .unwrap_or_else(|_| "100000,1000000,3000000".into())
        .split(',')
        .map(|v| v.parse().unwrap())
        .collect();
    let mut start = 0;
    let mut medians = Vec::new();
    let mut expected_count = None;
    for (round, size) in sizes.into_iter().enumerate() {
        grow(&mut store, graph, start.max(1_000), size);
        start = size;
        let mut holds = Vec::new();
        for sample in 0..7 {
            let input = episode(1 + round * 7 + sample);
            store.conn.profile(Some(sql_profile));
            let clock = Instant::now();
            let (result, profile) = store.observe_poststate(|s| crate::tool_episode(s, &input));
            let elapsed = clock.elapsed().as_secs_f64() * 1000.;
            store.conn.profile(None);
            SQL.with(|s| {
                for (sql, elapsed) in s.take() {
                    eprintln!("sql_ms={} sql={sql}", elapsed.as_millis());
                }
            });
            let result = result.unwrap();
            let _ = store.take_deferred_embed();
            assert_eq!(result["outcome"], "created");
            assert!(result["count"].as_u64().unwrap() > 0);
            assert_eq!(
                *expected_count.get_or_insert(result["count"].clone()),
                result["count"]
            );
            for node in input["nodes"].as_array().unwrap() {
                let entity = store
                    .lookup(&format!("{NS}{}", node["name"].as_str().unwrap()))
                    .unwrap()
                    .unwrap();
                assert!(store.entity_in_graph(entity, graph).unwrap());
                assert!(!store.entity_in_graph(entity, 0).unwrap());
            }
            eprintln!(
                "scale size={size} sample={sample} held_ms={elapsed:.3} poststate={profile:?}"
            );
            if sample > 0 {
                holds.push(elapsed);
            }
        }
        holds.sort_by(f64::total_cmp);
        medians.push(holds[3]);
        println!(
            "scale_summary size={size} p50_ms={:.3} p90_ms={:.3}",
            holds[3], holds[5]
        );
    }
    let low = medians.iter().copied().fold(f64::INFINITY, f64::min);
    let high = medians.iter().copied().fold(0., f64::max);
    assert!(
        high <= low * 2.,
        "episode p50 grew more than 2x: {medians:?}"
    );
}
