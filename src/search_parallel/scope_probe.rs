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

fn populate(store: &mut Store) -> Vec<String> {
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
    for i in 0..=76 {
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
    let graphs = populate(&mut store);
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
