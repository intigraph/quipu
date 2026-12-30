use super::*;

#[path = "fallback_tests.rs"]
mod fallback;
#[path = "field_tests.rs"]
mod fields;
#[path = "identity_tests.rs"]
mod identity;
#[path = "parity_tests.rs"]
mod parity;
#[path = "phase_tests.rs"]
mod phases;
#[path = "ranking_tests.rs"]
mod ranking;
#[path = "scope_probe.rs"]
mod scope_probe;
#[path = "shard_count_tests.rs"]
mod shard_count;
#[path = "vector_probe.rs"]
mod vector_probe;

const AT: &str = "2026-11-30T00:00:00Z";
const ROOT: &str = crate::schema::ROOT_GRAPH_IRI;

fn add(store: &mut Store, graph: Option<&str>, entity: &str, text: &str) {
    let data = format!("<{entity}> <http://www.w3.org/2000/01/rdf-schema#label> {text:?} .");
    let id = graph.map_or(0, |g| store.graph_create(g).unwrap());
    crate::rdf::ingest_rdf_to_graph(
        store,
        data.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        id,
    )
    .unwrap();
    let id = store.lookup(entity).unwrap().unwrap();
    store
        .vector_store()
        .embed_entity(id, text, &[1.0, 0.0], AT)
        .unwrap();
}

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("main.db").to_str().unwrap()).unwrap();
    store.initialize_lexical_index().unwrap();
    add(
        &mut store,
        None,
        "urn:shared",
        "dinosaur names root directive",
    );
    add(
        &mut store,
        Some("urn:memory:directives"),
        "urn:directive:20261130",
        "dinosaur names November directive",
    );
    add(
        &mut store,
        Some("urn:memory:directives"),
        "urn:shared",
        "dinosaur names shared directive",
    );
    store.backfill_lexical_batch(100).unwrap();
    (dir, store)
}

fn search(store: &Store) -> Value {
    crate::tool_search(
        store,
        &json!({"mode":"keyword","query":"dinosaur names","verbose":true}),
    )
    .unwrap()
}

#[test]
fn default_fanout_preserves_graph_and_entity_identity() {
    let (_dir, store) = fixture();
    let out = search(&store);
    assert_eq!(out["search_scope"]["execution"], "parallel-graphs/v1");
    assert_eq!(out["search_scope"]["partial"], false, "{out}");
    assert_eq!(out["count"], 3);
    let rows = out["results"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["entity"] == "urn:directive:20261130"));
    let shared: Vec<_> = rows
        .iter()
        .filter(|r| r["entity"] == "urn:shared")
        .collect();
    assert_eq!(shared.len(), 2);
    assert_ne!(shared[0]["graph"], shared[1]["graph"]);
    for row in shared {
        assert_eq!(row["provenance"].as_array().unwrap().len(), 1);
        assert_eq!(row["graphs"], json!([row["graph"]]));
        assert_eq!(row["provenance"][0]["graph"], row["graph"]);
        assert!(row["provenance"].as_array().unwrap().iter().all(|p| {
            p["normalized_score"]
                .as_f64()
                .is_some_and(|n| (0.0..=1.0).contains(&n))
        }));
    }
    assert!(
        out["context_results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["entity"] == "urn:directive:20261130")
    );
    let again = search(&store);
    assert_eq!(
        out["results"], again["results"],
        "completion order must not change ranking"
    );
    for reader in store.search_readers.borrow().values() {
        let mut guard = reader.lock().unwrap();
        let reader = guard.as_mut().unwrap();
        assert!(reader.conn.execute("DELETE FROM facts", []).is_err());
    }
}

#[test]
fn explicit_scope_exclusions_and_invalid_selectors_are_preserved() {
    let (_dir, mut store) = fixture();
    let root = crate::tool_search(
        &store,
        &json!({"query":"dinosaur names","mode":"keyword","graph":ROOT}),
    )
    .unwrap();
    assert_eq!(root["count"], 1);
    assert_eq!(root["search_scope"]["searched"], 1);
    assert_eq!(root["search_scope"]["skipped"], 0);
    assert_eq!(root["search_scope"]["shards"].as_array().unwrap().len(), 1);
    store
        .search_config_mut()
        .exclude_graphs
        .push("urn:memory:directives".into());
    assert_eq!(search(&store)["count"], 1);
    for input in [
        json!({"query":"x","mode":"bogus"}),
        json!({"query":"x","graph":"urn:unknown"}),
        json!({"query":"x","graph":ROOT,"all_graphs":true}),
        json!({"query":"x","rrf_k":0}),
    ] {
        assert!(crate::tool_search(&store, &input).is_err(), "{input}");
    }
}

#[test]
fn automatic_search_embeds_once_and_finds_a_directive_without_vectors() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Provider(Arc<AtomicUsize>);
    impl crate::EmbeddingProvider for Provider {
        fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![1.0, 0.0])
        }
        fn dimension(&self) -> usize {
            2
        }
    }
    let (_dir, mut store) = fixture();
    let directive = store.lookup("urn:directive:20261130").unwrap().unwrap();
    store
        .conn
        .execute("DELETE FROM vectors WHERE entity_id=?1", [directive])
        .unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    store.set_embedding_provider(Arc::new(Provider(count.clone())));
    let out =
        crate::tool_search(&store, &json!({"query":"dinosaur names","verbose":true})).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(out["search_scope"]["partial"], false, "{out}");
    assert!(
        out["context_results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["entity"] == "urn:directive:20261130"),
        "{out}"
    );
    for row in out["context_results"].as_array().unwrap() {
        assert!(crate::mcp::tools::search_confidence::valid_admitted_row(
            &out["context"],
            row
        ));
    }
}

#[test]
fn attached_directive_database_is_searched_and_identified() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.db");
    let raw = dir.path().join("raw.db");
    let attachment = dir.path().join("directives.db");
    {
        let mut store = Store::open(main.to_str().unwrap()).unwrap();
        store.initialize_lexical_index().unwrap();
        add(&mut store, None, "urn:root", "dinosaur names root");
        store.backfill_lexical_batch(100).unwrap();
        let mut store = Store::open(raw.to_str().unwrap()).unwrap();
        store.initialize_lexical_index().unwrap();
        add(
            &mut store,
            Some("urn:memory:directives"),
            "urn:directive:20261130",
            "dinosaur names November directive",
        );
        store.backfill_lexical_batch(100).unwrap();
    }
    crate::store::respace::respace_file(&raw, &attachment, 3).unwrap();
    let mut store = Store::open_with_attachments(
        main.to_str().unwrap(),
        &[crate::store::attach::Attachment::read_only(
            "directives",
            attachment.to_str().unwrap(),
        )],
    )
    .unwrap();
    store.search_config_mut().max_search_shards = 1;
    let out = search(&store);
    assert_eq!(out["search_scope"]["partial"], false, "{out}");
    let row = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["entity"] == "urn:directive:20261130")
        .unwrap();
    assert_eq!(row["provenance"][0]["store"], "directives");
    assert_eq!(row["provenance"][0]["graph"], "urn:memory:directives");
}

#[test]
fn a_slow_shard_returns_partial_without_waiting_for_its_worker() {
    let (_dir, mut store) = fixture();
    search(&store); // Warm both independent readers.
    let reader = store
        .search_readers
        .borrow()
        .iter()
        .find(|((_, graph), _)| graph == "urn:memory:directives")
        .unwrap()
        .1
        .clone();
    {
        let guard = reader.lock().unwrap();
        guard
            .as_ref()
            .unwrap()
            .conn
            .progress_handler(
                1,
                Some(|| {
                    std::thread::sleep(Duration::from_millis(250));
                    true
                }),
            )
            .unwrap();
    }
    // The extra test reference must not itself label the worker busy.
    drop(reader);
    store.search_config_mut().shard_timeout_ms = 60;
    let started = std::time::Instant::now();
    let out = crate::tool_search(
        &store,
        &json!({"query":"dinosaur names","embedding":[1.0,0.0],"mode":"semantic","verbose":true}),
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_millis(200), "{out}");
    assert_eq!(out["search_scope"]["partial"], true, "{out}");
    assert_eq!(out["count"], 1, "healthy ROOT shard must survive: {out}");
    let coverage = out["search_scope"]["shards"].as_array().unwrap();
    assert!(
        coverage
            .iter()
            .any(|s| s["graph"] == "urn:memory:directives" && s["status"] == "timeout")
    );
    // No synchronous join on the sleeper: next request reports busy as partial.
    let out = search(&store);
    assert!(
        out["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["status"] == "busy")
    );
}

#[test]
fn reader_limit_preserves_results_and_serial_rollback() {
    let (_dir, mut store) = fixture();
    let reference = search(&store);
    store.search_config_mut().max_search_shards = 1;
    let out = search(&store);
    assert_eq!(out["results"], reference["results"]);
    assert_eq!(out["search_scope"]["partial"], false);
    assert_eq!(out["search_scope"]["searched"], 2);
    assert_eq!(out["search_scope"]["skipped"], 0);
    assert_eq!(store.search_readers.borrow().len(), 1);
    store.search_config_mut().parallel = false;
    let serial = search(&store);
    assert!(serial["search_scope"].get("execution").is_none());
    assert_eq!(serial["count"], 3);
}

#[test]
#[ignore = "synthetic timing probe; run explicitly with --nocapture"]
fn four_graph_hybrid_timing_probe() {
    let (_dir, mut store) = fixture();
    for graph in [
        None,
        Some("urn:memory:directives"),
        Some("urn:memory:notes"),
        Some("urn:memory:decisions"),
    ] {
        for index in 0..100 {
            add(
                &mut store,
                graph,
                &format!("urn:probe:{}:{index}", graph.unwrap_or("root")),
                "dinosaur names synthetic directive",
            );
        }
    }
    while !store.backfill_lexical_batch(1000).unwrap().complete {}
    let mut p95 = Vec::new();
    for graphs in [
        vec![ROOT],
        vec![
            ROOT,
            "urn:memory:directives",
            "urn:memory:notes",
            "urn:memory:decisions",
        ],
    ] {
        let input = json!({"mode":"hybrid", "query":"dinosaur names", "embedding":[1.0,0.0], "graphs":graphs});
        let mut timings = Vec::new();
        for sample in 0..105 {
            let start = std::time::Instant::now();
            let out = crate::tool_search(&store, &input).unwrap();
            assert!(out["count"].as_u64().unwrap() > 0);
            assert_eq!(out["search_scope"]["partial"], false);
            if sample >= 5 {
                timings.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        timings.sort_by(f64::total_cmp);
        eprintln!(
            "four_graph_hybrid N={} samples=100 p50_ms={:.3} p95_ms={:.3}",
            graphs.len(),
            timings[49],
            timings[94]
        );
        p95.push(timings[94]);
    }
    assert!(p95[1] <= p95[0] * 1.3, "N=1/N=4 p95_ms: {p95:?}");
}

#[test]
fn automatic_keyword_fanout_preserves_fallback_reason() {
    let (_dir, store) = fixture();
    let out = crate::tool_search(&store, &json!({"query":"dinosaur names"})).unwrap();
    assert_eq!(out["ranking"], "keyword");
    assert_eq!(out["search_mode"], "keyword");
    assert_eq!(out["mode_reason"], "no_embedding_provider");
    assert_eq!(out["retrieval"]["mode"], "lexical");
    assert_eq!(out["retrieval"]["status"], "degraded");
    assert_eq!(out["search_scope"]["partial"], false);
    assert!(
        out["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("similarity").is_none())
    );
}

#[test]
fn unindexed_fanout_reports_lexical_evidence_and_contract() {
    let (_dir, mut store) = fixture();
    store.search_config_mut().keyword = false;
    let out = crate::tool_search(&store, &json!({"query":"dinosaur names"})).unwrap();
    assert_eq!(out["ranking"], "lexical");
    assert_eq!(out["retrieval"]["contract"], "quipu-lexical-results/v1");
    assert_eq!(out["retrieval"]["status"], "degraded");
    assert!(out["count"].as_u64().unwrap() > 0);
    assert!(
        out["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("similarity").is_none())
    );
}

#[test]
fn explicit_validation_errors_are_not_partial_successes() {
    let (_dir, store) = fixture();
    for (input, message) in [
        (
            json!({"mode":"semantic","query":"dinosaur names"}),
            "no embedding provider",
        ),
        (
            json!({"mode":"keyword","query":"dinosaur names","embedding":[1.0,0.0]}),
            "does not accept embedding",
        ),
        (
            json!({"mode":"keyword","query":"dinosaur names","infer_types":"yes"}),
            "infer_types must be boolean",
        ),
    ] {
        let error = crate::tool_search(&store, &input).unwrap_err();
        assert!(error.to_string().contains(message), "{input}: {error}");
    }
}

#[test]
fn storage_failure_still_returns_named_partial_coverage() {
    let (_dir, store) = fixture();
    let out = run(
        &store,
        &json!({"mode":"keyword","query":"dinosaur names"}),
        |reader, input| {
            if input["graph"] == ROOT {
                return Err(Error::Store("synthetic unavailable reader".into()));
            }
            crate::tool_search(reader, input)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(out["search_scope"]["partial"], true);
    assert_eq!(out["search_scope"]["searched"], 1);
    assert_eq!(out["search_scope"]["skipped"], 1);
    assert_eq!(out["retrieval"]["status"], "partial");
    assert_eq!(out["complete"], false);
    assert!(out["count"].as_u64().unwrap() > 0);
    assert!(
        out["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["graph"] == ROOT && s["status"] == "error")
    );
}

#[test]
fn allocated_writable_shard_hybrid_reads_new_terms_and_vectors_without_restart() {
    let dir = tempfile::tempdir().unwrap();
    let home_path = dir.path().join("home.db");
    let graph_path = dir.path().join("library.db");
    let mut home = Store::open(home_path.to_str().unwrap()).unwrap();
    home.initialize_lexical_index().unwrap();
    let space = home.allocate_term_space("library").unwrap();
    let mut graph = Store::create_in_space(graph_path.to_str().unwrap(), space).unwrap();
    graph.initialize_lexical_index().unwrap();
    let iri = "https://example.org/graphs/library";
    add(
        &mut graph,
        Some(iri),
        "https://example.org/first",
        "clockwork library",
    );
    graph.backfill_lexical_batch(100).unwrap();
    drop(home);
    let home = Store::open_with_attachments(
        home_path.to_str().unwrap(),
        &[crate::store::attach::Attachment::read_only(
            "library",
            graph_path.to_str().unwrap(),
        )],
    )
    .unwrap();
    let input = json!({"graph":iri,"query":"clockwork", "embedding":[1.0,0.0],
        "mode":"hybrid","alpha":0.5,"verbose":true});
    let first = crate::tool_search(&home, &input).unwrap();
    assert_eq!(first["search_scope"]["execution"], "parallel-graphs/v1");
    assert_eq!(first["count"], 1, "{first}");
    add(
        &mut graph,
        Some(iri),
        "https://example.org/later",
        "clockwork later",
    );
    graph.backfill_lexical_batch(100).unwrap();
    let later = crate::tool_search(&home, &input).unwrap();
    assert_eq!(later["count"], 2, "{later}");
    assert_eq!(later["search_scope"]["partial"], false, "{later}");
    for name in ["first", "later"] {
        let entity = format!("https://example.org/{name}");
        let row = later["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["entity"] == entity)
            .unwrap();
        assert_eq!(row["provenance"][0]["store"], "library");
        assert_eq!(row["provenance"][0]["graph"], iri);
        assert_eq!(
            graph.lookup(&entity).unwrap().unwrap() / crate::schema::SPACE_SIZE,
            space
        );
    }
}

#[test]
fn regression_single_root_waits_past_shard_budget_on_real_search_path() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_dir, mut store) = fixture();
    search(&store); // Also delay the independent ROOT reader used by the old path.
    for ((_, graph), reader) in store.search_readers.borrow().iter() {
        if graph == ROOT {
            let once = AtomicBool::new(false);
            reader
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .conn
                .progress_handler(
                    1,
                    Some(move || {
                        if !once.swap(true, Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        false
                    }),
                )
                .unwrap();
        }
    }
    store.search_config_mut().shard_timeout_ms = 5;
    let delayed = Arc::new(AtomicBool::new(false));
    let observed = delayed.clone();
    // Deterministic proxy for large-store reader/search work: delay the real
    // SQLite path once instead of relying on machine-dependent fixture timing.
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                if !observed.swap(true, Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(40));
                }
                false
            }),
        )
        .unwrap();
    let _budget =
        crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(2000)));
    let started = std::time::Instant::now();
    let out = crate::tool_search(
        &store,
        &json!({
            "mode":"keyword", "query":"dinosaur names", "graph":ROOT
        }),
    )
    .unwrap();
    assert!(delayed.load(Ordering::SeqCst));
    assert!(started.elapsed() >= Duration::from_millis(40));
    assert_eq!(out["count"], 1, "{out}");
    assert_eq!(out["search_scope"]["partial"], false);
    assert_eq!(out["search_scope"]["shards"][0]["status"], "complete");
    assert!(out["results"][0]["provenance"].is_array());
}

#[test]
fn regression_all_slow_shards_return_explicit_timeout_instead_of_empty_success() {
    let (_dir, mut store) = fixture();
    store.search_config_mut().shard_timeout_ms = 5;
    let error = run(
        &store,
        &json!({"mode":"keyword","query":"dinosaur names"}),
        |reader, input| {
            std::thread::sleep(Duration::from_millis(40));
            crate::tool_search(reader, input)
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::RequestTimeout { .. }), "{error}");
}

#[test]
fn automatic_shard_budget_tracks_request_budget() {
    assert_eq!(crate::SearchConfig::default().shard_timeout_ms, 0);
    assert_eq!(shard_budget(0, Some(10_000)), 8_000);
    assert_eq!(shard_budget(0, None), 30_000);
    assert_eq!(shard_budget(750, Some(10_000)), 750);
    assert_eq!(shard_budget(750, Some(100)), 100);
}

#[path = "shared_tests.rs"]
mod shared_tests;

#[test]
fn repeated_tail_hit_with_one_reader() {
    let (_dir, mut store) = fixture();
    store.search_config_mut().max_search_shards = 1;
    let input = json!({"mode":"keyword","query":"November","verbose":true});
    let runs = [(); 3].map(|_| crate::tool_search(&store, &input).unwrap());
    assert_eq!(
        runs.each_ref().map(|out| out["count"].as_u64().unwrap()),
        [1; 3]
    );
    for out in runs {
        assert_eq!(out["results"][0]["graph"], "urn:memory:directives");
        assert_eq!(store.search_readers.borrow().len(), 1);
    }
}

#[test]
fn deadline_covers_running_and_waiting_shards() {
    let (_dir, mut store) = fixture();
    add(
        &mut store,
        Some("urn:tail"),
        "urn:tail-hit",
        "dinosaur names",
    );
    store.backfill_lexical_batch(100).unwrap();
    store.search_config_mut().max_search_shards = 1;
    store.search_config_mut().shard_timeout_ms = 200;
    let out = run(
        &store,
        &json!({"query":"dinosaur names","mode":"keyword"}),
        |reader, input| {
            if input["graph"] == "urn:memory:directives" {
                std::thread::sleep(Duration::from_millis(500));
            }
            crate::tool_search(reader, input)
        },
    )
    .unwrap()
    .unwrap();
    let scope = &out["search_scope"];
    assert_eq!(scope["partial"], true);
    assert_eq!(scope["searched"], 1);
    assert_eq!(scope["skipped"], 2);
    assert_eq!(scope["shards"].as_array().unwrap().len(), 3);
    for shard in scope["shards"].as_array().unwrap() {
        assert_eq!(
            shard["status"],
            if shard["graph"] == ROOT {
                "complete"
            } else {
                "timeout"
            }
        );
    }
    assert_eq!(out["complete"], false);
}

#[test]
fn busy_reader_stays_reserved_while_other_slot_refills() {
    let (_dir, mut store) = fixture();
    store.search_config_mut().max_search_shards = 2;
    search(&store);
    let key = (
        store.conn.path().unwrap().to_owned(),
        "urn:memory:directives".to_owned(),
    );
    let busy = store.search_readers.borrow()[&key].clone();
    add(
        &mut store,
        Some("urn:tail"),
        "urn:tail-hit",
        "dinosaur names",
    );
    store.backfill_lexical_batch(100).unwrap();
    let out = search(&store);
    let scope = &out["search_scope"];
    assert_eq!(scope["searched"], 2);
    assert_eq!(scope["skipped"], 1);
    assert!(
        scope["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["graph"] == "urn:memory:directives" && s["status"] == "busy")
    );
    assert_eq!(out["count"], 2);
    assert_eq!(store.search_readers.borrow().len(), 2);
    assert!(Arc::ptr_eq(&busy, &store.search_readers.borrow()[&key]));
    store.search_config_mut().max_search_shards = 1;
    assert!(matches!(
        crate::tool_search(&store, &json!({"query":"dinosaur names","mode":"keyword"})),
        Err(Error::RequestTimeout { .. })
    ));
    drop(busy);
    assert_eq!(search(&store)["search_scope"]["searched"], 3);
}

#[test]
fn prefix_exclusions_remove_shards_before_reader_allocation() {
    let (_dir, mut store) = fixture();
    store.search_config_mut().exclude_graph_prefixes = vec!["urn:memory:".into()];
    add(
        &mut store,
        Some("urn:memory:new"),
        "urn:new",
        "dinosaur names",
    );
    add(
        &mut store,
        Some("urn:example:live"),
        "urn:live",
        "dinosaur names",
    );
    let out = search(&store);
    let scope = &out["search_scope"];
    assert_eq!(scope["prefix_excluded"], 2);
    assert_eq!(scope["searched"], 2);
    assert_eq!(scope["skipped"], 0);
    assert_eq!(scope["graphs"], json!([ROOT, "urn:example:live"]));
    assert!(!scope.to_string().contains("urn:memory:directives"));
    assert_eq!(store.search_readers.borrow().len(), 2);
}
