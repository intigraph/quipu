use axum::extract::State;
use quipu::{EmbeddingProvider, Store};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct ForbiddenEmbed(Arc<AtomicUsize>);

#[tokio::test]
async fn fresh_http_defaults_search_without_a_model() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("fresh.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    quipu::ingest_rdf(
        &mut store,
        br#"<urn:library> <http://www.w3.org/2000/01/rdf-schema#label> "Clockwork" ."#.as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let readers = super::super::ReadPool::open(path, &store, 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let response =
        super::super::tools::search(State(shared), axum::Json(json!({"query":"Clockwork"})))
            .await
            .unwrap();
    let response = body_json(response).await;
    assert_eq!(response["count"], 1);
    assert_eq!(response["ranking"], "keyword");
    assert_eq!(response["mode_reason"], "no_embedding_provider");
}

impl EmbeddingProvider for ForbiddenEmbed {
    fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(quipu::Error::InvalidValue("keyword must not embed".into()))
    }
    fn dimension(&self) -> usize {
        2
    }
}

#[tokio::test]
async fn keyword_http_uses_wal_reader_without_embedding_or_writer_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("corpus.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    store.search_config_mut().keyword = true;
    store.search_config_mut().anchored = true;
    store.search_config_mut().hybrid = true;
    store.search_config_mut().mode = "keyword".into();
    store.search_config_mut().named_graphs = true;
    store.initialize_lexical_index().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    // Count query-time provider calls, not the independent fixture write hook.
    store.embedding_config_mut().auto_embed = false;
    store.set_embedding_provider(Arc::new(ForbiddenEmbed(calls.clone())));
    let datum = quipu::Datum {
        entity: store.intern("https://example.org/device").unwrap(),
        attribute: store
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap(),
        value: quipu::Value::Str("walneedle".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    store
        .transact(&[datum], "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    let graph = store.graph_create("urn:test:keyword:graph").unwrap();
    let named = quipu::Datum {
        entity: store.intern("https://example.org/named-device").unwrap(),
        attribute: store
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap(),
        value: quipu::Value::Str("walneedle namedneedle".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    store
        .transact_to_graph(&[named], "2026-01-01T00:00:00Z", None, None, graph)
        .unwrap();
    let readers = super::super::ReadPool::open(path, &store, 1);
    assert_eq!(readers.len(), 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = shared.clone();
    let worker = std::thread::spawn(move || {
        let _hold = holder.lock();
        ready_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    ready_rx.recv().unwrap();
    let mut results = Vec::new();
    for (input, count) in [
        (json!({"mode":"keyword","query":"walneedle"}), 2),
        (
            json!({"mode":"keyword","query":"walneedle","graph":"urn:quipu:graph:root"}),
            1,
        ),
        (
            json!({"mode":"keyword","query":"walneedle","graph":"urn:quipu:graph:root","anchor":"https://example.org/device","anchor_mode":"filter","explain":true}),
            1,
        ),
        (
            json!({"mode":"hybrid","alpha":0,"query":"walneedle","graph":"urn:quipu:graph:root","anchor":"https://example.org/device"}),
            1,
        ),
        (json!({"query":"walneedle"}), 2),
        (json!({"mode":"hybrid","alpha":0,"query":"walneedle"}), 2),
        (
            json!({"mode":"keyword","query":"walneedle","graph":"urn:test:keyword:graph"}),
            1,
        ),
        (
            json!({"mode":"keyword","query":"walneedle","all_graphs":true}),
            2,
        ),
        (
            json!({"mode":"keyword","query":"walneedle","graphs":["urn:test:keyword:graph"]}),
            1,
        ),
    ] {
        let ranking = if input.get("anchor").is_some() {
            "anchored"
        } else {
            "keyword"
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            super::super::tools::search(State(shared.clone()), axum::Json(input)),
        )
        .await;
        results.push((result, count, ranking));
    }
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    for (result, count, ranking) in results {
        let result = body_json(result.unwrap().unwrap()).await;
        assert_eq!(result["count"], count);
        assert_eq!(result["ranking"], ranking);
        assert!(result.get("ignored_fields").is_none());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn semantic_embedding_does_not_wait_for_a_busy_reader() {
    use quipu::KnowledgeVectorStore as _;
    struct SignalEmbed(std::sync::mpsc::Sender<()>);
    impl EmbeddingProvider for SignalEmbed {
        fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
            let _ = self.0.send(());
            Ok(vec![1., 0.])
        }
        fn dimension(&self) -> usize {
            2
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("corpus.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    let entity = store.intern("https://example.org/one").unwrap();
    let datum = quipu::Datum {
        entity,
        attribute: store
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap(),
        value: quipu::Value::Str("one".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    store
        .transact(&[datum], "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    store
        .embed_entity(entity, "one", &[1., 0.], "2026-01-01T00:00:00Z")
        .unwrap();
    let (embedded_tx, embedded_rx) = std::sync::mpsc::channel();
    store.set_embedding_provider(Arc::new(SignalEmbed(embedded_tx)));
    let readers = super::super::ReadPool::open(path, &store, 1);
    assert_eq!(readers.len(), 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let holder = shared.clone();
    let worker = std::thread::spawn(move || {
        let hold = holder.readers.conns[0].lock();
        ready_tx.send(()).unwrap();
        let embedded_before_release = embedded_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .is_ok();
        drop(hold);
        embedded_before_release
    });
    ready_rx.recv().unwrap();
    let result =
        super::super::tools::search(State(shared.clone()), axum::Json(json!({"query":"one"})))
            .await
            .unwrap();
    let result = body_json(result).await;
    assert_eq!(
        result["count"], 1,
        "positive control: the vector search completed"
    );
    assert!(
        worker.join().unwrap(),
        "configuration lookup must not park embedding behind a busy reader"
    );
}

#[tokio::test]
async fn search_query_http_is_read_only_and_keyword_default_never_embeds() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("corpus.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    store.search_config_mut().keyword = true;
    store.initialize_lexical_index().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    // Count query-time provider calls, not the independent fixture write hook.
    store.embedding_config_mut().auto_embed = false;
    store.set_embedding_provider(Arc::new(ForbiddenEmbed(calls.clone())));
    let datum = quipu::Datum {
        entity: store.intern("https://example.org/device").unwrap(),
        attribute: store
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap(),
        value: quipu::Value::Str("walneedle".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: quipu::Op::Assert,
    };
    store
        .transact(&[datum], "2026-01-01T00:00:00Z", None, None)
        .unwrap();
    let readers = super::super::ReadPool::open(path, &store, 1);
    assert_eq!(readers.len(), 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = shared.clone();
    let worker = std::thread::spawn(move || {
        let _hold = holder.lock();
        ready_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    ready_rx.recv().unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::super::tools::search_query(
            State(shared.clone()),
            axum::Json(json!({"query":"walneedle","sparql":"SELECT ?s ?label WHERE {?s <http://www.w3.org/2000/01/rdf-schema#label> ?label}"})),
        ),
    )
    .await;
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    let result = body_json(result.unwrap().unwrap()).await;
    assert_eq!(result["result"]["count"], 1);
    assert_eq!(result["retrieval_mode"], "keyword");
    assert!(result.get("ignored_fields").is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // Existing /search defaults to semantic and must still call the provider.
    let semantic =
        super::super::tools::search(State(shared), axum::Json(json!({"query":"walneedle"}))).await;
    assert!(semantic.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn existing_store_needs_explicit_keyword_activation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.db");
    drop(Store::open(path.to_str().unwrap()).unwrap());
    let mut store = Store::open(path.to_str().unwrap()).unwrap();
    assert!(!store.created_fact_schema());
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    assert!(!store.search_config().keyword);
    assert!(store.lexical_progress().unwrap().is_none());
    let explicit: quipu::SearchConfig = toml::from_str("keyword = true").unwrap();
    super::super::base::apply_search(&mut store, &explicit);
    assert!(store.search_config().keyword);
    assert!(store.lexical_progress().unwrap().is_some());
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    assert!(store.search_config().keyword);
}

struct FixedEmbed;

impl EmbeddingProvider for FixedEmbed {
    fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
    fn dimension(&self) -> usize {
        2
    }
}

/// Serve `store` with a fixed provider and one labelled entity, then POST /search.
async fn http_search_with_provider(
    mut store: Store,
    path: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    store.set_embedding_provider(Arc::new(FixedEmbed));
    quipu::ingest_rdf(
        &mut store,
        br#"<urn:library> <http://www.w3.org/2000/01/rdf-schema#label> "Clockwork" ."#.as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let readers = super::super::ReadPool::open(path, &store, 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    body_json(
        super::super::tools::search(State(shared), axum::Json(body))
            .await
            .unwrap(),
    )
    .await
}

/// aegis-t8gy: an existing store whose default keyword setting was suppressed
/// at startup must SAY so on the HTTP route, instead of a silent semantic answer.
#[tokio::test]
async fn http_search_reports_suppressed_keyword_default_on_existing_store() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("existing.db");
    let path = db.to_str().unwrap();
    drop(Store::open(path).unwrap());
    let mut store = Store::open(path).unwrap();
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    assert!(
        !store.search_config().keyword,
        "precondition: default suppressed"
    );
    let out = http_search_with_provider(store, path, json!({"query":"Clockwork"})).await;
    let retrieval = &out["retrieval"];
    assert_eq!(retrieval["embedding_source"], "server", "{out}");
    assert_eq!(retrieval["mode"], "semantic", "{out}");
    assert_eq!(retrieval["status"], "degraded", "{out}");
    let keyword = &retrieval["backends"]["keyword"];
    assert_eq!(keyword["default_suppressed"], true, "{out}");
    assert_eq!(keyword["initialized"], false, "{out}");
    let notice = retrieval["backends"]["notice"].as_str().unwrap();
    assert!(notice.contains("keyword = true explicitly"), "{notice}");
    assert!(notice.contains("quipu search-index backfill"), "{notice}");
}

/// Only the HTTP handler may mark an embedding as server-derived: a caller's
/// copy of the marker is stripped and its vector keeps the caller contract.
#[tokio::test]
async fn http_search_strips_caller_supplied_server_embedding_marker() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("caller.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    let body = json!({"query":"Clockwork","embedding":[1.0,0.0],
                      quipu::SERVER_DERIVED_EMBEDDING: true});
    let out = http_search_with_provider(store, path, body).await;
    assert!(out.get("retrieval").is_none(), "{out}");
}

/// A fresh store with a provider and a complete keyword index answers with an
/// ok backend state and no notice.
#[tokio::test]
async fn http_search_reports_live_backends_without_notice() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fresh-provider.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    let out = http_search_with_provider(store, path, json!({"query":"Clockwork"})).await;
    let retrieval = &out["retrieval"];
    assert_eq!(retrieval["embedding_source"], "server", "{out}");
    assert_eq!(retrieval["status"], "ok", "{out}");
    assert_eq!(retrieval["backends"]["keyword"]["complete"], true, "{out}");
    assert_eq!(
        retrieval["backends"]["semantic"]["provider_configured"], true,
        "{out}"
    );
    assert!(retrieval["backends"].get("notice").is_none(), "{out}");
}

#[tokio::test]
async fn default_http_search_admits_a_lexical_only_match_with_a_provider() {
    use quipu::KnowledgeVectorStore as _;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hybrid.db");
    let path = db.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    super::super::base::apply_search(&mut store, &quipu::SearchConfig::default());
    quipu::ingest_rdf(
        &mut store,
        br#"<https://example.org/lexical> <http://www.w3.org/2000/01/rdf-schema#label> "Clockwork orchid" .
            <https://example.org/vector> <http://www.w3.org/2000/01/rdf-schema#label> "Distant topic" ."#.as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    ).unwrap();
    let entity = store.lookup("https://example.org/vector").unwrap().unwrap();
    store
        .embed_entity(entity, "Distant topic", &[1., 0.], "2026-01-01T00:00:00Z")
        .unwrap();
    store.set_embedding_provider(Arc::new(FixedEmbed));
    let readers = super::super::ReadPool::open(path, &store, 1);
    let shared = Arc::new(super::super::StoreHandle::serving(
        store,
        readers,
        path,
        Default::default(),
    ));
    let search = |body| super::super::tools::search(State(shared.clone()), axum::Json(body));
    let semantic = search(json!({"query":"Clockwork orchid","mode":"semantic"}))
        .await
        .unwrap();
    let semantic = body_json(semantic).await;
    assert_eq!(semantic["context"]["outcome"], "NO CONTEXT");
    let automatic = search(json!({"query":"Clockwork orchid","verbose":true}))
        .await
        .unwrap();
    let automatic = body_json(automatic).await;
    assert_eq!(automatic["ranking"], "hybrid");
    assert_eq!(automatic["retrieval"]["mode"], "hybrid");
    assert_eq!(automatic["context"]["outcome"], "CONTEXT");
    assert!(
        automatic["context_results"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |row| row["entity"] == "https://example.org/lexical" && row["similarity"].is_null()
            )
    );
}

async fn body_json(response: axum::response::Response) -> serde_json::Value {
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[cfg(feature = "owl")]
#[tokio::test]
async fn neighborhood_embeds_once_before_taking_the_store_lock() {
    struct Signal(std::sync::mpsc::Sender<()>);
    impl EmbeddingProvider for Signal {
        fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
            self.0.send(()).unwrap();
            Ok(vec![1., 0.])
        }
        fn dimension(&self) -> usize {
            2
        }
    }
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().anchored = true;
    store.search_config_mut().neighborhood = true;
    let (sender, receiver) = std::sync::mpsc::channel();
    store.set_embedding_provider(Arc::new(Signal(sender)));
    let shared = Arc::new(super::super::StoreHandle::writer_only(store));
    let input = json!({"query":"costs","mode":"hybrid","graph":"urn:quipu:graph:root",
        "neighborhood":{"scope":"strict","seed_query":"engine","via":["urn:p"]},
        "ontology":{"names":["architecture"]}});
    let mut invalid = input.clone();
    invalid["anchor"] = json!("urn:unsupported");
    assert!(
        super::super::tools::search(State(shared.clone()), axum::Json(invalid))
            .await
            .is_err()
    );
    assert!(receiver.try_recv().is_err());
    let holder = shared.clone();
    let (ready, started) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _guard = holder.lock();
        ready.send(()).unwrap();
        receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        receiver
    });
    started.recv().unwrap();
    assert!(
        super::super::tools::search(State(shared.clone()), axum::Json(input))
            .await
            .is_err()
    );
    assert!(worker.join().unwrap().try_recv().is_err());
    assert!(shared.lock().lexical_progress().unwrap().is_none());
}

#[tokio::test]
async fn neighborhood_switch_preserves_legacy_search_bytes() {
    async fn legacy(enabled: bool) -> axum::body::Bytes {
        let mut store = Store::open_in_memory().unwrap();
        store.search_config_mut().neighborhood = enabled;
        store.initialize_lexical_index().unwrap();
        store.backfill_lexical_batch(10).unwrap();
        quipu::ingest_rdf(
            &mut store,
            br#"<urn:a> <http://www.w3.org/2000/01/rdf-schema#label> "engine" ."#.as_slice(),
            oxrdfio::RdfFormat::Turtle,
            None,
            "2026-01-01T00:00:00Z",
            None,
            None,
        )
        .unwrap();
        let shared = Arc::new(super::super::StoreHandle::writer_only(store));
        let response = super::super::tools::search(
            State(shared),
            axum::Json(json!({"query":"engine","mode":"keyword"})),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
    }
    assert_eq!(legacy(false).await, legacy(true).await);
}
