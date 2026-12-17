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
        .map_or(1, |v| v.parse::<usize>().unwrap());
    assert!(scale > 0);
    // At scale ten: 480k x 384-dimensional vectors, comparable to a
    // 477k-vector store. The default is a one-tenth-size offline control.
    for (tag, count, graph, every, text) in [
        ("root", 44_000 * scale, 0, 1, "other root text"),
        ("record", 20_000 * scale, g, 5, "dinosaur names"),
    ] {
        let first: i64 = store
            .conn
            .query_row("SELECT max(id)+1 FROM terms", [], |r| r.get(0))
            .unwrap();
        let count = i64::try_from(count).unwrap();
        let end = first + count;
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x+1<?1)
             INSERT INTO terms(id,iri) SELECT ?2+x,?3 || x FROM n",
                rusqlite::params![count, first, format!("urn:fixture:{tag}:")],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors SELECT id,?3,?4,?5,NULL FROM terms
             WHERE id>=?1 AND id<?2 AND (id-?1)%?6=0",
                rusqlite::params![first, end, text, embedding, AT, every],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
             SELECT id,?3,?4,?5,?6,?7,1 FROM terms WHERE id>=?1 AND id<?2",
                rusqlite::params![
                    first,
                    end,
                    label,
                    crate::Value::Str(text.into()).to_bytes(),
                    graph,
                    tx,
                    AT
                ],
            )
            .unwrap();
        if graph != 0 {
            store.conn.execute(
                "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<49)
                 INSERT INTO facts(e,a,v,g,tx,valid_from,op)
                 SELECT id,?3,CAST(?4 || x AS BLOB),?5,?6,?7,1 FROM terms CROSS JOIN n WHERE id>=?1 AND id<?2",
                rusqlite::params![first, end, edge, crate::Value::Str("edge:".into()).to_bytes(), graph, tx, AT],
            ).unwrap();
        }
        println!("populated {tag} subjects={count}");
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
    println!("lexical backfill complete");
    let request = json!({"mode":"hybrid","query":"dinosaur names","embedding":vec![1.0;384],
        "limit":10,"explain":true,"graphs":[ROOT,"urn:memory:directives",records,"urn:memory:inferred"]});
    // Make the tiny control vectors dimension-compatible with the records.
    store
        .conn
        .execute("UPDATE vectors SET embedding=?1", [embedding])
        .unwrap();
    store.search_config_mut().shard_timeout_ms = 3000;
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
        assert_eq!(out["count"], 10, "{out}");
    }
    let p95 = elapsed.into_iter().max().unwrap();
    println!("six-run nearest-rank p95_ms={}", p95.as_millis());
    assert!(p95 < std::time::Duration::from_secs(2), "{p95:?}");
}

// Two broad planes share one file. Alternate their rows so a stable tie
// exercises both candidate walks without starving either graph.
#[test]
#[ignore = "offline broad-shard phase comparison; run with --nocapture"]
fn broad_sibling_phase_probe() {
    let (_dir, mut store) = fixture();
    let records = "urn:memory:records";
    let inferred = "urn:memory:inferred";
    add(
        &mut store,
        Some(inferred),
        "urn:fixture:inferred",
        "dinosaur names",
    );
    let graph = store.graph_create(records).unwrap();
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let tx = store.latest_tx_id().unwrap();
    let embedding = crate::vector::f32_slice_to_bytes(&vec![1.0; 384]);
    let first: i64 = store
        .conn
        .query_row("SELECT max(id)+1 FROM terms", [], |r| r.get(0))
        .unwrap();
    let count = 48_000;
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x+1<?1)
         INSERT INTO terms(id,iri) SELECT ?2+x,'urn:fixture:item:' || x FROM n",
            [count, first],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE vectors SET embedding=?1", [&embedding])
        .unwrap();
    store.conn.execute(
        "INSERT INTO vectors SELECT id,'dinosaur names',?2,?3,NULL FROM terms WHERE id>=?1 AND id<?4 ORDER BY id",
        rusqlite::params![first,embedding,AT,first+count],
    ).unwrap();
    store.conn.execute(
        "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
         SELECT id,?2,?3,CASE WHEN id%3=0 THEN ?4 ELSE 0 END,?5,?6,1 FROM terms WHERE id>=?1 AND id<?7",
        rusqlite::params![first,label,crate::Value::Str("dinosaur names".into()).to_bytes(),graph,tx,AT,first+count],
    ).unwrap();
    store.conn.execute_batch("COMMIT; UPDATE lexical_progress SET cursor=0,highwater=(SELECT max(rowid) FROM facts),complete=0").unwrap();
    while !store.backfill_lexical_batch(10_000).unwrap().complete {}
    store.search_config_mut().shard_timeout_ms = 3000;
    let request = json!({"mode":"hybrid","query":"dinosaur names","embedding":vec![1.0;384],
        "limit":10,"explain":true,"graphs":[ROOT,"urn:memory:directives",records,inferred]});
    let mut oracle = None;
    for shared in [false, true] {
        super::super::INDEPENDENT_SCANS.set(!shared);
        let mut p95 = std::time::Duration::ZERO;
        for sample in 0..6 {
            let start = std::time::Instant::now();
            let out = crate::tool_search(&store, &request).unwrap();
            let elapsed = start.elapsed();
            p95 = p95.max(elapsed);
            println!(
                "shared={shared} sample={sample} elapsed_ms={} scope={}",
                elapsed.as_millis(),
                out["search_scope"]
            );
            assert_eq!(out["search_scope"]["partial"], false);
            assert_eq!(out["count"], 10);
            assert_eq!(
                oracle.get_or_insert_with(|| out["results"].clone()),
                &out["results"]
            );
        }
        println!(
            "shared={shared} six-run nearest-rank p95_ms={}",
            p95.as_millis()
        );
        if shared {
            assert!(p95 < std::time::Duration::from_secs(2), "{p95:?}");
        }
    }
}

#[test]
fn hybrid_workers_score_broad_siblings_once_per_request() {
    use std::sync::atomic::Ordering::Relaxed;

    let (_dir, store) = fixture();
    let request = json!({"mode":"hybrid","query":"dinosaur names","embedding":[1.0,0.0],
        "limit":10,"explain":true,"graphs":[ROOT,"urn:memory:directives"]});
    let run = |independent| {
        INDEPENDENT_SCANS.set(independent);
        SCORED.with(|count| count.store(0, Relaxed));
        let out = crate::tool_search(&store, &request).unwrap();
        assert_eq!(out["search_scope"]["partial"], false);
        assert_eq!(out["count"], 2);
        (
            out["results"].clone(),
            SCORED.with(|count| count.load(Relaxed)),
        )
    };
    let vectors = store.vector_store().vector_count().unwrap();
    let (oracle, before) = run(true);
    assert_eq!(before, vectors + 1, "only one owner belongs to both graphs");
    for _ in 0..2 {
        let (results, after) = run(false);
        assert_eq!(results, oracle);
        assert_eq!(after, vectors);
    }
}
