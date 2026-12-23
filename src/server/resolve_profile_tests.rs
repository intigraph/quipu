use super::*;
use axum::{Router, body::Body, http::Request, middleware, routing::post};
use serde_json::json;
use tower::ServiceExt;

struct Provider;
impl quipu::embedding::EmbeddingProvider for Provider {
    fn dimension(&self) -> usize {
        8
    }
    fn embed_text(&self, _: &str) -> quipu::Result<Vec<f32>> {
        Ok(vec![0.5; 8])
    }
}

fn app(warm: bool, provider: bool) -> Router {
    let mut store = quipu::Store::open_in_memory().unwrap();
    store.resolution_config_mut().cache_labels = true;
    if provider {
        store.set_embedding_provider(Arc::new(Provider));
    }
    if warm {
        assert!(store.prepare_resolution_index().unwrap());
    }
    Router::new()
        .route("/resolve", post(crate::tools::resolve_probe))
        .route("/hybrid_search", post(crate::tools::hybrid_search))
        .with_state(Arc::new(crate::StoreHandle::writer_only(store)))
}

async fn probe(app: Router, body: &str) -> (u16, Report) {
    let request = Request::post("/resolve")
        .header("content-type", "application/json")
        .header(HEADER, "spoof")
        .extension(Worker)
        .body(Body::from(body.to_owned()))
        .unwrap();
    let response = app
        .layer(middleware::from_fn(crate::request_middleware::log_request))
        .oneshot(request)
        .await
        .unwrap();
    assert!(!response.headers().contains_key(HEADER));
    let report = response.extensions().get::<Report>().unwrap().clone();
    assert!(report.valid && report.reconciles(), "{report:?}");
    assert!(!serde_json::to_string(&report).unwrap().contains("secret"));
    (response.status().as_u16(), report)
}

#[tokio::test]
async fn concurrent_probes_keep_cache_provider_and_shape_local() {
    let ((a, cold), (b, warm)) = tokio::join!(
        probe(app(false, false), r#"{"name":"secret"}"#),
        probe(
            app(true, true),
            r#"{"name":"secret","properties":{"key":"secret"}}"#
        )
    );
    assert_eq!((a, b), (200, 200));
    assert_eq!((cold.cache, cold.shape), (Cache::Cold, Shape::Name));
    assert_eq!((warm.cache, warm.shape), (Cache::Hit, Shape::Properties));
    assert!(!cold.phases_ns.contains_key(&VectorSearch));
    for phase in [
        Ingress,
        Admission,
        Dispatch,
        Connection,
        Input,
        Labels,
        EmbedQuery,
        VectorSearch,
        Candidates,
        Rank,
        Serialization,
        Egress,
    ] {
        assert!(warm.phases_ns.contains_key(&phase), "{phase:?}");
    }
}

#[tokio::test]
async fn early_errors_before_and_after_extraction() {
    let (status, parse) = probe(app(false, false), "{").await;
    assert!(status >= 400);
    assert_eq!(parse.handler_ns, None);
    let (status, input) = probe(app(false, false), "{}").await;
    assert!(status >= 400);
    assert!(input.handler_ns.is_some());
    assert!(!input.phases_ns.contains_key(&Labels));
}

#[test]
fn routed_worker_is_exclusive_and_rejects_gaps_and_overlaps() {
    let primary = Call::new(Instant::now(), false);
    primary.phase(Routing);
    primary.phase(Ipc);
    let worker = Call::new(Instant::now(), true);
    worker.enter(&json!({"name":"secret"}));
    worker.phase(Labels);
    worker.exit();
    let nested = worker.finish();
    primary.receive(Some(&serde_json::to_string(&nested).unwrap()));
    primary.phase(Egress);
    let report = primary.finish();
    assert!(report.valid && report.reconciles());
    assert_eq!(report.worker_ns, Some(nested.total_ns));
    assert_eq!(report.route, Route::Routed);
    // Shifting both boundaries preserves all duration sums but creates
    // a gap at entry and overlap at exit.
    let mut shifted = nested.clone();
    shifted.total_ns += 1;
    *shifted.phases_ns.get_mut(&Egress).unwrap() += 1;
    assert!(shifted.reconciles());
    shifted.handler_start_ns = shifted.handler_start_ns.map(|ns| ns + 1);
    shifted.handler_end_ns = shifted.handler_end_ns.map(|ns| ns + 1);
    assert!(!shifted.reconciles());
    let mut broken = nested.clone();
    broken.total_ns += 1;
    assert!(!broken.reconciles());
    *broken.phases_ns.get_mut(&Labels).unwrap() += 1;
    assert!(!broken.reconciles());
    let mut short = Report {
        valid: true,
        ..Report::default()
    };
    short.phases_ns.insert(Ipc, 0);
    short.include(nested);
    assert!(!short.valid);
}

#[test]
fn transport_timeout_and_late_blocking_work_cannot_add_another_completion() {
    let primary = Call::new(Instant::now(), false);
    primary.phase(Routing);
    primary.phase(Ipc);
    let report = primary.finish();
    assert_eq!(report.route, Route::Unobserved);
    assert_eq!(report.worker_ns, None);
    let direct = Call::new(Instant::now(), false);
    direct.enter(&json!({}));
    let partial = direct.finish();
    assert!(!partial.valid);
    direct.exit();
    assert!(direct.inner.lock().sealed);
    assert_eq!(partial.handler_end_ns, None);
}

#[tokio::test]
async fn identical_fixture_wire_and_observer_cost() {
    use axum::body::to_bytes;
    let fixture = app(true, false);
    let mut samples = [Vec::new(), Vec::new()];
    let mut wire = None;
    for iteration in 0..101 {
        for index in [iteration % 2, 1 - iteration % 2] {
            let request = Request::post("/resolve")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"name":"example"}"#))
                .unwrap();
            let dispatch = fixture.clone().oneshot(request);
            let start = Instant::now();
            let response = if index == 0 {
                dispatch.await.unwrap()
            } else {
                let profile = Call::new(start, false);
                let response = REQUEST.scope(profile.clone(), dispatch).await.unwrap();
                let report = profile.finish();
                assert!(report.valid && report.reconciles());
                assert_eq!(report.cache, Cache::Hit);
                assert!(report.phases_ns.contains_key(&Labels));
                metrics::observe("test", &report, false);
                std::hint::black_box(serde_json::json!(report));
                response
            };
            let ns = start.elapsed().as_nanos();
            assert_eq!(response.status(), 200);
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            assert_eq!(wire.get_or_insert_with(|| bytes.clone()), &bytes);
            if iteration > 0 {
                samples[index].push(ns);
            }
        }
    }
    // Pair before sorting to cancel drift between alternating probes.
    let mut deltas: Vec<i128> = samples[1]
        .iter()
        .zip(&samples[0])
        .map(|(&on, &off)| on as i128 - off as i128)
        .collect();
    deltas.sort_unstable();
    for sample in &mut samples {
        sample.sort_unstable();
    }
    let median = deltas[49];
    let mut deviations = deltas
        .iter()
        .map(|d| (d - median).abs())
        .collect::<Vec<_>>();
    deviations.sort_unstable();
    eprintln!(
        "100 warm pairs ns without={} observed={} paired_delta={median} MAD={} p10={} p90={}",
        samples[0][49], samples[1][49], deviations[49], deltas[9], deltas[89]
    );
    // Allow scheduling noise and slow builds, catch sustained large regressions.
    assert!(
        median <= 100_000.max(samples[0][49] as i128 / 2),
        "paired overhead {median} ns"
    );
}

#[tokio::test]
async fn worker_guard_returns_private_profile() {
    // Run with a private key in a child so parallel tests never see worker mode.
    const KEY: &str = "QUIPU_READ_WORKER_KEY";
    if std::env::var(KEY).as_deref() != Ok("fixture-key") {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "resolve_profile::tests::worker_guard_returns_private_profile",
            ])
            .env(KEY, "fixture-key")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    }
    let worker = crate::process_pool::protect_worker(
        app(true, false).layer(middleware::from_fn(crate::request_middleware::log_request)),
    );
    let primary = Call::new(Instant::now(), false);
    primary.phase(Routing);
    primary.phase(Ipc);
    let response = worker
        .oneshot(
            Request::post("/resolve")
                .header("content-type", "application/json")
                .header("x-quipu-read-worker-key", "fixture-key")
                .header(HEADER, "spoof")
                .body(Body::from(r#"{"name":"example"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.extensions().get::<Report>().is_none());
    let counters = response.headers()[crate::handle::resolution_cache::HEADER]
        .to_str()
        .unwrap();
    let snapshot = quipu::resolution::cache_counters::snapshot();
    assert_eq!(
        serde_json::from_str::<[u64; 15]>(counters).unwrap(),
        snapshot
    );
    crate::handle::resolution_cache::receive(42, counters);
    let mut output = String::new();
    crate::handle::resolution_cache::render(&mut output);
    // The isolated fixture runs both ends in one process.
    assert!(output.contains(&format!(
        "quipu_resolution_label_index_total{{outcome=\"hit\"}} {}\n",
        snapshot[0] * 2
    )));
    primary.receive(Some(response.headers()[HEADER].to_str().unwrap()));
    primary.phase(Egress);
    let report = primary.finish();
    assert!(report.valid && report.reconciles(), "{report:?}");
    assert_eq!(report.route, Route::Routed);
    assert_eq!(report.cache, Cache::Hit);
    assert!(report.phases_ns.contains_key(&Labels));
}

#[tokio::test]
async fn hybrid_search_worker_profile_distinguishes_scope_and_reconciles() {
    for scoped in [false, true] {
        let mut body = json!({"query":"secret"});
        if scoped {
            body["sparql"] = json!("SELECT ?s WHERE { ?s a <urn:Missing> }");
        }
        let request = Request::post("/hybrid_search")
            .header("content-type", "application/json")
            .extension(Worker)
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app(true, true)
            .layer(middleware::from_fn(crate::request_middleware::log_request))
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let report = response.extensions().get::<Report>().unwrap();
        assert!(report.valid && report.reconciles(), "{report:?}");
        assert_eq!(
            report.shape,
            if scoped {
                Shape::Scoped
            } else {
                Shape::Unscoped
            }
        );
        assert_eq!(report.phases_ns.contains_key(&Sparql), scoped);
        for phase in [
            Admission,
            Dispatch,
            Connection,
            EmbedQuery,
            VectorSearch,
            Candidates,
            VectorCount,
            Serialization,
        ] {
            assert!(report.phases_ns.contains_key(&phase), "{report:?}");
        }
        assert!(!serde_json::to_string(report).unwrap().contains("secret"));
        metrics::observe("hybridfixture", report, true);
        let mut text = String::new();
        metrics::render(&mut text);
        assert!(text.contains("quipu_hybrid_search_phase_seconds_sum{client=\"hybridfixture\""));
        assert!(!text.contains("quipu_resolve_phase_seconds_sum{client=\"hybridfixture\""));
    }
}

/// Offline latency probe with two independent commits before each local write.
#[tokio::test]
#[ignore = "generates 300,000 labels and times 40 requests"]
async fn interleaved_label_commits_latency() {
    use quipu::{
        Store,
        store::Datum,
        types::{Op, Value as FactValue},
    };
    const AT: &str = "2026-01-01";
    fn append(store: &mut Store, ids: std::ops::Range<usize>) {
        let attribute = store
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap();
        let batch: Vec<_> = ids
            .map(|id| Datum {
                entity: store.intern(&format!("urn:sample:{id}")).unwrap(),
                attribute,
                value: FactValue::Str(format!("Sample record {id}")),
                valid_from: AT.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect();
        store.transact(&batch, AT, None, None).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("labels.db");
    let path = path.to_str().unwrap();
    let mut other = Store::open(path).unwrap();
    // Preallocate fixture terms in one transaction to avoid a disk sync per IRI.
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(
            "WITH RECURSIVE ids(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM ids WHERE n<299999)
             INSERT INTO terms(iri) SELECT 'urn:sample:' || n FROM ids",
        )
        .unwrap();
    for start in (0..300_000).step_by(5000) {
        append(&mut other, start..start + 5000);
        if start % 50_000 == 0 {
            eprintln!("Seeded {} labels", start + 5000);
        }
    }
    let store = Store::open(path).unwrap();
    let shared = Arc::new(crate::StoreHandle::writer_only(store));
    let app = Router::new()
        .route("/resolve", post(crate::tools::resolve_probe))
        .with_state(shared.clone());
    let mut samples = Vec::new();
    for start in (300_000..300_120).step_by(3) {
        assert!(shared.lock().prepare_resolution_index().unwrap());
        append(&mut other, start..start + 1);
        append(&mut other, start + 1..start + 2);
        append(&mut shared.lock(), start + 2..start + 3);
        let begin = std::time::Instant::now();
        let (status, report) = probe(app.clone(), r#"{"name":"Unrelated query"}"#).await;
        samples.push(begin.elapsed());
        assert_eq!(status, 200);
        eprintln!("{:?} {:?}", report.cache, samples.last().unwrap());
    }
    samples.sort_unstable();
    eprintln!("p50 {:?}, p95 {:?}", samples[19], samples[37]);
}
