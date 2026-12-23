use super::*;

fn fixture() -> (Arc<Registry>, Context) {
    let registry = Arc::new(Registry::default());
    let context = Context(Some(Arc::new(Accounting {
        call: None,
        registry: registry.clone(),
        seconds: Mutex::new([None; LABELS.len()]),
    })));
    (registry, context)
}

fn render(registry: &Registry) -> String {
    let mut text = String::new();
    registry.render(&mut text);
    text
}

#[test]
fn repeated_phase_work_is_one_request_sample_with_exact_buckets_and_sum() {
    let (registry, context) = fixture();
    let accounting = context.0.as_ref().unwrap();
    accounting.add(Phase::Hydration, 0.25);
    accounting.add(Phase::Hydration, 0.5);
    accounting.add(Phase::Vector, 1.5);
    drop(context);
    let text = render(&registry);
    for expected in [
        "_sum{phase=\"hydration\"} 0.75",
        "_count{phase=\"hydration\"} 1",
        "_bucket{phase=\"hydration\",le=\"0.5\"} 0",
        "_bucket{phase=\"hydration\",le=\"0.75\"} 1",
        "_bucket{phase=\"hydration\",le=\"+Inf\"} 1",
        "_sum{phase=\"vector\"} 1.5",
        "_count{phase=\"embedding\"} 0",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert_eq!(
        text.lines().filter(|line| line.contains("_count{")).count(),
        6
    );
}

#[test]
fn timers_preserve_errors_and_nested_scopes_restore_on_panic() {
    assert!(phase(Phase::Embedding).is_none());
    let (registry, context) = fixture();
    let result = context.run(|| {
        let _timer = phase(Phase::Embedding).unwrap();
        let panic = std::panic::catch_unwind(|| {
            run(false, || {
                assert!(phase(Phase::Embedding).is_none());
                panic!("probe");
            });
        });
        assert!(panic.is_err());
        assert!(phase(Phase::Ranking).is_some());
        Err::<(), _>("original failure")
    });
    assert_eq!(result, Err("original failure"));
    assert!(phase(Phase::Embedding).is_none());
    drop(context);
    let text = render(&registry);
    assert!(text.contains("_count{phase=\"embedding\"} 1"));
    assert!(text.contains("_count{phase=\"ranking\"} 1"));
}

#[test]
fn shard_context_without_explain_accumulates_and_waits_for_late_workers() {
    let (registry, context) = fixture();
    let trace = context.run(|| crate::search_trace::shard::Trace::new(&serde_json::json!({})));
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        rx.recv().unwrap();
        trace.run(|| {
            let captured = Context::capture();
            captured.0.as_ref().unwrap().add(Phase::Keyword, 0.25);
            captured.0.as_ref().unwrap().add(Phase::Keyword, 0.5);
        });
        assert!(phase(Phase::Keyword).is_none());
    });
    drop(context);
    assert!(render(&registry).contains("_count{phase=\"keyword\"} 0"));
    tx.send(()).unwrap();
    worker.join().unwrap();
    assert!(render(&registry).contains("_sum{phase=\"keyword\"} 0.75"));
    assert!(render(&registry).contains("_count{phase=\"keyword\"} 1"));
}

#[test]
fn disabled_library_calls_do_not_create_observations() {
    run(false, || {
        for phase_name in [
            Phase::Vector,
            Phase::Keyword,
            Phase::Hydration,
            Phase::Serialization,
        ] {
            assert!(phase(phase_name).is_none());
        }
    });
}

#[test]
fn real_search_modes_keep_results_and_only_observe_executed_phases() {
    use crate::vector::KnowledgeVectorStore;
    use serde_json::json;
    struct Provider;
    impl crate::EmbeddingProvider for Provider {
        fn embed_text(&self, _: &str) -> crate::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0])
        }
        fn dimension(&self) -> usize {
            2
        }
    }
    let mut store = crate::Store::open_in_memory().unwrap();
    store.embedding_config_mut().auto_embed = false;
    store.search_config_mut().keyword = true;
    store.search_config_mut().hybrid = true;
    store.initialize_lexical_index().unwrap();
    crate::ingest_rdf(
        &mut store,
        br#"<urn:memory> <http://www.w3.org/2000/01/rdf-schema#label> "Memory scheduler" ."#
            .as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    let entity = store.lookup("urn:memory").unwrap().unwrap();
    store
        .embed_entity(
            entity,
            "Memory scheduler",
            &[1.0, 0.0],
            "2026-01-01T00:00:00Z",
        )
        .unwrap();
    store.set_embedding_provider(Arc::new(Provider));
    for (mode, embedding, vector, keyword, ranking) in [
        ("semantic", 1, 1, 0, 1),
        ("keyword", 0, 0, 1, 0),
        ("hybrid", 1, 1, 1, 1),
    ] {
        let input = json!({"query":"Memory","mode":mode});
        let expected = crate::tool_search(&store, &input).unwrap();
        let (registry, context) = fixture();
        let actual = context.run(|| crate::tool_search(&store, &input)).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual["count"], 1);
        drop(context);
        let text = render(&registry);
        for (label, count) in [
            ("embedding", embedding),
            ("vector", vector),
            ("keyword", keyword),
            ("ranking", ranking),
            ("hydration", 1),
            ("serialization", 0),
        ] {
            assert!(
                text.contains(&format!("_count{{phase=\"{label}\"}} {count}")),
                "{mode}: {text}"
            );
        }
    }
}

#[cfg(feature = "owl")]
#[test]
fn neighborhood_phases_are_isolated() {
    use crate::vector::KnowledgeVectorStore as _;
    use serde_json::json;
    let (registry, context) = fixture();
    let mut store = crate::Store::open_in_memory().unwrap();
    store.search_config_mut().anchored = true;
    let input = json!({"graph":"urn:quipu:graph:root","mode":"hybrid","query":"costs",
        "neighborhood":{"scope":"strict","seed_query":"engine","via":["urn:affects"]},
        "ontology":{"names":["architecture"]},"embedding":[1,0]});
    let mut text = String::new();
    context.run(|| assert!(crate::tool_search(&store, &input).is_err()));
    registry.neighborhood.render(&mut text);
    assert!(
        text.lines()
            .filter(|l| l.contains("_count{"))
            .all(|l| l.ends_with(" 0"))
    );
    store.search_config_mut().neighborhood = true;
    store.initialize_lexical_index().unwrap();
    store.backfill_lexical_batch(10).unwrap();
    let at = "2026-01-01T00:00:00Z";
    store
        .embed_entity(store.intern("urn:a").unwrap(), "engine", &[1., 0.], at)
        .unwrap();
    store
        .load_ontology("architecture", "<urn:a> <urn:p> <urn:b> .", at)
        .unwrap();
    context.run(|| {
        let out = crate::tool_search(&store, &input).unwrap();
        let _timer = neighborhood::phase(neighborhood::Phase::Serialization);
        serde_json::to_vec(&out).unwrap()
    });
    drop(context);
    assert!(
        render(&registry)
            .lines()
            .filter(|l| l.contains("_count{"))
            .all(|l| l.ends_with(" 0"))
    );
    text.clear();
    registry.neighborhood.render(&mut text);
    let counts: Vec<_> = text
        .lines()
        .filter(|l| l.starts_with("quipu_neighborhood_phase_seconds_count"))
        .collect();
    assert_eq!(counts.len(), 6);
    assert!(
        counts
            .iter()
            .all(|l| l.contains("scope=\"strict\"") && l.ends_with(" 1")),
        "{counts:?}"
    );
    assert!(!text.contains("engine") && !text.contains("urn:"));
}
