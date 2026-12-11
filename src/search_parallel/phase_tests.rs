use super::*;

#[test]
fn explained_shards_observe_branches_without_changing_results() {
    let (_dir, store) = fixture();
    for mode in ["keyword", "semantic", "hybrid"] {
        for graph in [None, Some(ROOT)] {
            let mut request = json!({"mode":mode,"query":"dinosaur names","verbose":true});
            if mode != "keyword" {
                request["embedding"] = json!([1.0, 0.0]);
            }
            if let Some(graph) = graph {
                request["graph"] = json!(graph);
            }
            let plain = crate::tool_search(&store, &request).unwrap();
            assert!(plain["search_scope"]["shards"][0].get("phase_ms").is_none());
            request["explain"] = json!(true);
            let explained = crate::tool_search(&store, &request).unwrap();
            assert_eq!(plain["count"], explained["count"]);
            let identity = |out: &Value| {
                out["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| (r["entity"].clone(), r["score"].clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(identity(&plain), identity(&explained));
            for shard in explained["search_scope"]["shards"].as_array().unwrap() {
                let phases = &shard["phase_ms"];
                assert_eq!(phases["semantic"].is_null(), mode == "keyword");
                assert_eq!(phases["lexical"].is_null(), mode == "semantic");
                assert_eq!(phases["fusion"].is_null(), mode != "hybrid");
                assert_eq!(phases["graph_membership"].is_null(), mode == "keyword");
                assert!(phases["embedding"].is_null());
            }
        }
    }
}

#[test]
fn coordinator_can_observe_completed_phases_before_a_worker_finishes() {
    let trace = crate::search_trace::shard::Trace::new(&json!({"explain":true}));
    let (ready, received) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let worker = trace.clone();
    let join = std::thread::spawn(move || {
        worker.run(|| {
            {
                let _phase = crate::search_trace::phase(crate::search_trace::Phase::Lexical);
            }
            let _phase = crate::search_trace::phase(crate::search_trace::Phase::Semantic);
            ready.send(()).unwrap();
            wait.recv().unwrap();
        });
    });
    received.recv().unwrap();
    let mut coverage = json!({"status":"timeout"});
    trace.annotate(&mut coverage);
    assert!(coverage["phase_ms"]["lexical"].is_u64());
    assert!(coverage["phase_ms"]["semantic"].is_null());
    release.send(()).unwrap();
    join.join().unwrap();
    trace.annotate(&mut coverage);
    assert!(coverage["phase_ms"]["semantic"].is_u64());
}

#[test]
#[ignore = "offline million-fact phase probe; invoke explicitly with --nocapture"]
fn large_records_phase_probe() {
    let (_dir, mut store) = fixture();
    let records = "urn:memory:records";
    let g = store.graph_create(records).unwrap();
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let edge = store.intern("urn:fixture:edge").unwrap();
    let tx = store.latest_tx_id().unwrap();
    let embedding = crate::vector::f32_slice_to_bytes(&vec![1.0; 384]);
    store.conn.execute_batch("BEGIN").unwrap();
    let scale = std::env::var("QUIPU_SEARCH_PROBE_SCALE")
        .ok()
        .map(|v| v.parse::<usize>().unwrap())
        .unwrap_or(1);
    assert!(scale > 0);
    // At scale ten: 480k x 384-dimensional vectors, comparable to a
    // 477k-vector store. The default is a one-tenth-size offline control.
    for index in 0..44_000 * scale {
        let id = store.intern(&format!("urn:fixture:root:{index}")).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors VALUES(?1,'other root text',?2,?3,NULL)",
                rusqlite::params![id, embedding, AT],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,0,?4,?5,1)",
                rusqlite::params![
                    id,
                    label,
                    crate::Value::Str("other root text".into()).to_bytes(),
                    tx,
                    AT
                ],
            )
            .unwrap();
    }
    for index in 0..20_000 * scale {
        let id = store
            .intern(&format!("urn:fixture:record:{index}"))
            .unwrap();
        if index % 5 == 0 {
            store
                .conn
                .execute(
                    "INSERT INTO vectors VALUES(?1,'dinosaur names',?2,?3,NULL)",
                    rusqlite::params![id, embedding, AT],
                )
                .unwrap();
        }
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)",
                rusqlite::params![
                    id,
                    label,
                    crate::Value::Str("dinosaur names".into()).to_bytes(),
                    g,
                    tx,
                    AT
                ],
            )
            .unwrap();
        for value in 0..50 {
            store
                .conn
                .execute(
                    "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)",
                    rusqlite::params![id, edge, crate::Value::Ref(value).to_bytes(), g, tx, AT],
                )
                .unwrap();
        }
    }
    store.conn.execute_batch("COMMIT").unwrap();
    add(
        &mut store,
        Some("urn:memory:inferred"),
        "urn:fixture:inferred",
        "dinosaur names",
    );
    store.conn.execute_batch("UPDATE lexical_progress SET cursor=0,highwater=(SELECT max(rowid) FROM facts),complete=0").unwrap();
    while !store.backfill_lexical_batch(10_000).unwrap().complete {}
    let request = json!({"mode":"hybrid","query":"dinosaur names","embedding":vec![1.0;384],
        "limit":10,"explain":true,"graphs":[ROOT,"urn:memory:directives",records,"urn:memory:inferred"]});
    // Make the tiny control vectors dimension-compatible with the records.
    store
        .conn
        .execute("UPDATE vectors SET embedding=?1", [embedding])
        .unwrap();
    let mut elapsed = Vec::new();
    println!(
        "fixture scale={scale} vectors={} records_subjects={} records_facts={}",
        48_000 * scale + 4,
        20_000 * scale,
        1_020_000 * scale
    );
    for sample in 0..6 {
        let start = std::time::Instant::now();
        let out = crate::tool_search(&store, &request).unwrap();
        elapsed.push(start.elapsed());
        println!(
            "sample={sample} elapsed_ms={} scope={}",
            start.elapsed().as_millis(),
            out["search_scope"]
        );
        assert_eq!(out["search_scope"]["partial"], false, "{out}");
    }
    let p95 = elapsed.into_iter().max().unwrap();
    println!("six-run nearest-rank p95_ms={}", p95.as_millis());
    assert!(p95 < std::time::Duration::from_secs(2), "{p95:?}");
}
