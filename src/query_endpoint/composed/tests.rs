use super::*;
use crate::StoreHandle;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
    routing::post,
};
use quipu::{
    Store,
    graph_catalog::{Budget, GraphSet, GraphSetCatalog, Route},
    read_authorization::ComposedReadReservation,
    store::graph_owner::{GraphSetOwner, GraphSetRouter},
};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const GRAPH: &str = "urn:app";
const ITEMS: &str = "urn:items";
const FACT: &str = "<urn:s> <urn:p> \"answer\" .";
const COMMENTS: &str = "<urn:comment> <https://schema.org/parentItem> <urn:item> .
<urn:comment> <urn:text> \"Lab comment\" .
<urn:comment> <urn:author> \"lab\" .
<urn:comment> <urn:number> \"1\" .
<urn:comment> <urn:created> \"2026-01-01\" .
<urn:comment> <urn:kind> <urn:Comment> .";
struct Fx {
    router: Arc<GraphSetRouter>,
    _dir: tempfile::TempDir,
    state: SharedStore,
    legacy: SharedStore,
    registry: std::path::PathBuf,
    /// Runs once at the next recheck, for a change made during a read.
    during: During,
}
type During = Arc<std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>>;

fn registry() -> String {
    json!({"version":1,"credentials":[{"credential_id":"reader", "principal":"urn:reader",
        "audience":"quipu", "token_sha256":format!("{:x}",Sha256::digest(b"test-reader"))}]})
    .to_string()
}
fn adopted(root: &std::path::Path, name: &str) -> Store {
    let path = root.join(format!("{name}.db"));
    drop(Store::open(path.to_str().unwrap()).unwrap());
    Store::adopt(path.to_str().unwrap()).unwrap();
    Store::open(path.to_str().unwrap()).unwrap()
}
fn write(store: &mut Store, graph: &str) {
    write_data(store, graph, FACT);
}
fn write_data(store: &mut Store, graph: &str, data: &str) {
    let graph = store.graph_create(graph).unwrap();
    quipu::rdf::ingest_rdf_to_graph(
        store,
        data.as_bytes(),
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
        graph,
    )
    .unwrap();
}
fn fx(barrier: bool) -> Fx {
    fx_with(barrier, false, None)
}

fn fx_with_history(barrier: bool, history: bool) -> Fx {
    fx_with(barrier, history, None)
}

fn fx_indexed(barrier: bool, index: Option<u8>) -> Fx {
    fx_with(barrier, false, index)
}

// #1446's second owner and #1442's substring index variants share this fixture.
// The `other` owner mounts only for unindexed runs, exactly as on each branch.
fn fx_with(barrier: bool, history: bool, index: Option<u8>) -> Fx {
    fx_bounded(barrier, history, index, 1 << 20)
}

fn fx_bounded(barrier: bool, history: bool, index: Option<u8>, max_response_bytes: usize) -> Fx {
    fx_configured(
        barrier,
        history,
        index,
        max_response_bytes,
        Duration::from_secs(10),
        false,
    )
}

fn fx_configured(
    barrier: bool,
    history: bool,
    index: Option<u8>,
    max_response_bytes: usize,
    timeout: Duration,
    log_query_admission: bool,
) -> Fx {
    fx_with_profile(
        barrier,
        history,
        index,
        max_response_bytes,
        timeout,
        log_query_admission,
        None,
    )
}

fn fx_with_profile(
    barrier: bool,
    history: bool,
    index: Option<u8>,
    max_response_bytes: usize,
    timeout: Duration,
    log_query_admission: bool,
    profile_query_bytes: Option<u64>,
) -> Fx {
    let query_bytes = profile_query_bytes.unwrap_or(32 << 20);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut source = adopted(&root, "legacy");
    source.graph_create(GRAPH).unwrap();
    source.graph_create(ITEMS).unwrap();
    source.graph_create("urn:other").unwrap();
    let mut routed = adopted(&root, "unspaced");
    routed.graph_create(GRAPH).unwrap();
    write(&mut routed, GRAPH);
    write_data(&mut routed, GRAPH, COMMENTS);
    write_data(&mut routed, ITEMS, "<urn:item> <urn:title> \"Lab item\" .");
    drop(routed);
    let path = root.join("application.db");
    quipu::store::respace::respace_file(&root.join("unspaced.db"), &path, 3).unwrap();
    let mut routed = Store::open(path.to_str().unwrap()).unwrap();
    if history {
        let graph = routed.committed_graph_id(GRAPH).unwrap().unwrap();
        quipu::rdf::ingest_rdf_to_graph(
            &mut routed,
            FACT.replace("answer", "later").as_bytes(),
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-02T00:00:00Z",
            None,
            None,
            graph,
        )
        .unwrap();
    }
    if index.is_some() {
        write(&mut source, quipu::schema::ROOT_GRAPH_IRI);
        write(&mut routed, "urn:ephemeral");
        source.graph_create("urn:ephemeral").unwrap();
        if index != Some(3) {
            while !source.backfill_substring_batch(100).unwrap().complete {}
        }
        if index != Some(0) {
            routed.initialize_substring_index().unwrap();
            if index.is_some_and(|i| i >= 2) {
                while !routed.backfill_substring_batch(100).unwrap().complete {}
            }
        }
    }
    let mut other = adopted(&root, "other-source");
    write(&mut other, "urn:other");
    drop(other);
    let other_path = root.join("other.db");
    quipu::store::respace::respace_file(&root.join("other-source.db"), &other_path, 4).unwrap();
    let other = Store::open(other_path.to_str().unwrap()).unwrap();
    let pin = |store: &Store, file: &str, graph: &str| Route {
        graph: graph.into(),
        file_id: file.into(),
        store_id: store.store_id().unwrap(),
        log_epoch: store.log_epoch().unwrap(),
        generation: 1,
        policy: "policy-v1".into(),
    };
    let catalog = Arc::new(
        GraphSetCatalog::new(
            1,
            &source.store_id().unwrap(),
            {
                let mut sets = vec![GraphSet {
                    owner: pin(&routed, "application", GRAPH),
                    graphs: if index.is_some() {
                        vec![GRAPH.into(), ITEMS.into(), "urn:ephemeral".into()]
                    } else {
                        vec![GRAPH.into(), ITEMS.into()]
                    },
                }];
                if index.is_none() {
                    sets.push(GraphSet {
                        owner: pin(&other, "other", "urn:other"),
                        graphs: vec!["urn:other".into()],
                    });
                }
                sets
            },
            Budget {
                max_owners: 2,
                queued_per_owner: 1,
                readers_per_owner: 1,
                max_queued: 2,
                max_connections: 8,
            },
            4,
        )
        .unwrap()
        .with_legacy_graphs(
            pin(&source, "legacy", quipu::schema::ROOT_GRAPH_IRI),
            vec![quipu::schema::ROOT_GRAPH_IRI.into()],
        )
        .unwrap(),
    );
    source.fence_routed_graph(GRAPH, 1, 1).unwrap();
    source.fence_routed_graph(ITEMS, 1, 1).unwrap();
    if index.is_some() {
        source.fence_routed_graph("urn:ephemeral", 1, 1).unwrap();
    } else {
        source.fence_routed_graph("urn:other", 1, 1).unwrap();
    }
    let admission = ComposedReadAdmission::for_graph_sets(
        catalog.clone(),
        if query_bytes > 32 << 20 {
            11 * 1024
        } else {
            1024
        },
        3,
        1,
        ComposedReadReservation {
            runtime_bytes: 16 << 20,
            view_bytes: 16 << 20,
            query_bytes,
            max_response_bytes,
        },
    )
    .unwrap();
    let owner = GraphSetOwner::prepare(
        catalog.clone(),
        &root,
        GRAPH,
        routed,
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    if index.is_some() {
        owner
            .update(&BTreeSet::from([GRAPH.to_owned()]), |store| {
                let g = store.committed_graph_id(GRAPH)?.unwrap();
                quipu::rdf::ingest_rdf_to_graph(
                    store,
                    &b"<urn:later> <urn:p> \"later answer\" ."[..],
                    oxrdfio::RdfFormat::NTriples,
                    None,
                    "2026-01-01T00:00:00Z",
                    None,
                    None,
                    g,
                )?;
                Ok(())
            })
            .unwrap();
    }
    let mut owners = vec![owner];
    if index.is_none() {
        owners.push(
            GraphSetOwner::prepare(
                catalog.clone(),
                &root,
                "urn:other",
                other,
                "policy-v1",
                admission.allocation(),
            )
            .unwrap(),
        );
    }
    let router = GraphSetRouter::admit(catalog, &source, owners).unwrap();
    let state = Arc::new(StoreHandle::writer_only(source));
    let dataset = GraphSetDataset::from_router(
        &router,
        &root,
        state.writer.clone(),
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    let registry_path = root.join("registry.json");
    std::fs::write(&registry_path, registry()).unwrap();
    let auth = quipu::config::ServerConfig {
        crew_credentials_file: Some(registry_path.to_string_lossy().into()),
        auth_token: Some("test-shared".into()),
        log_query_admission,
        log_query_phases: profile_query_bytes.is_some(),
        ..Default::default()
    };
    let revoke_path = registry_path.clone();
    let during = During::default();
    let serving = Serving {
        dataset,
        admission,
        timeout,
        auth,
        before_recheck: Some(Arc::new({
            let during = during.clone();
            move || {
                if barrier {
                    std::fs::write(&revoke_path, "{\"version\":1,\"credentials\":[]}").unwrap();
                }
                if let Some(run) = during.lock().unwrap().take() {
                    run();
                }
            }
        })),
    };
    state.central_reads.set(Arc::new(serving)).ok().unwrap();
    let mut legacy = Store::open_in_memory().unwrap();
    write(&mut legacy, GRAPH);
    write_data(&mut legacy, GRAPH, COMMENTS);
    write_data(&mut legacy, ITEMS, "<urn:item> <urn:title> \"Lab item\" .");
    if index.is_some() {
        write(&mut legacy, quipu::schema::ROOT_GRAPH_IRI);
        write(&mut legacy, "urn:ephemeral");
        while !legacy.backfill_substring_batch(100).unwrap().complete {}
        let g = legacy.committed_graph_id(GRAPH).unwrap().unwrap();
        quipu::rdf::ingest_rdf_to_graph(
            &mut legacy,
            &b"<urn:later> <urn:p> \"later answer\" ."[..],
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-01T00:00:00Z",
            None,
            None,
            g,
        )
        .unwrap();
    }
    Fx {
        router: Arc::new(router),
        _dir: dir,
        state,
        legacy: Arc::new(StoreHandle::writer_only(legacy)),
        registry: registry_path,
        during,
    }
}
async fn request(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    class: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let (status, _, body) = contract_request(state, input, accept, class, None).await;
    (status, body)
}
async fn contract_request(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    class: Option<&str>,
    contract: Option<&str>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let identity = class.map(|class| quipu::transaction_auth::Identity {
        principal: "urn:reader".into(),
        credential_id: Some("reader".into()),
        auth_class: class.into(),
        attestation: Default::default(),
    });
    send_contract(
        state,
        input,
        accept,
        identity,
        class.map(|_| "test-reader"),
        contract,
    )
    .await
}
async fn send(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    identity: Option<quipu::transaction_auth::Identity>,
    bearer: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let (status, _, body) = send_contract(state, input, accept, identity, bearer, None).await;
    (status, body)
}
async fn send_contract(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    identity: Option<quipu::transaction_auth::Identity>,
    bearer: Option<&str>,
    contract: Option<&str>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let app = Router::new()
        .route("/query", post(crate::query_endpoint::query_post_http))
        .with_state(state);
    let mut builder = Request::post("/query");
    if let Some(contract) = contract {
        builder = builder.header("x-quipu-require-substring", contract);
    }
    if let Some(bearer) = bearer {
        builder = builder.header("authorization", format!("Bearer {bearer}"));
    }
    let response = crate::auth::run_identified(
        identity,
        app.oneshot(
            builder
                .header("content-type", "application/json")
                .header("accept", accept)
                .body(Body::from(input.to_string()))
                .unwrap(),
        ),
    )
    .await
    .unwrap();
    (
        response.status(),
        response.headers().clone(),
        to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
}
#[tokio::test]
async fn routed_comment_parent_join_matches_legacy_with_attached_only_terms() {
    let f = fx(false);
    assert_eq!(f.state.writer.lock().lookup("urn:item").unwrap(), None);
    for (object, tail) in [
        ("<urn:item>", ""),
        ("?item", "GRAPH <urn:items> { ?item <urn:title> ?title }"),
    ] {
        let query = json!({"query":format!("SELECT ?s ?p ?o WHERE {{ GRAPH <urn:app> {{
            ?s <https://schema.org/parentItem> {object} . ?s ?p ?o }} {tail} }}"),
            "verbose":true});
        let selected = plan(f.state.central_reads.get().unwrap(), &query)
            .unwrap()
            .unwrap();
        let mut graphs =
            BTreeSet::from([quipu::schema::ROOT_GRAPH_IRI.to_owned(), GRAPH.to_owned()]);
        if !tail.is_empty() {
            graphs.insert(ITEMS.to_owned());
        }
        assert_eq!(selected, graphs);
        let expected = request(f.legacy.clone(), query.clone(), "", Some("named_bearer")).await;
        assert_eq!(expected.0, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&expected.1).unwrap()["count"],
            6
        );
        let actual = request(f.state.clone(), query, "", Some("named_bearer")).await;
        assert_eq!(actual, expected, "{tail}");
    }
}
#[tokio::test]
async fn routed_comment_parent_join_matches_with_duplicate_dictionary_ids() {
    let f = fx(false);
    // Intern the parent's IRI in ROOT as well as the respaced owner. The
    // composed view must match the owner's reference, not just ROOT's ID.
    write_data(
        &mut f.state.writer.lock(),
        quipu::schema::ROOT_GRAPH_IRI,
        "<urn:root-reference> <urn:parent> <urn:item> .",
    );
    let root_id = f.state.writer.lock().lookup("urn:item").unwrap().unwrap();
    let owner =
        Store::open_read_only(f._dir.path().join("application.db").to_str().unwrap()).unwrap();
    let owner_id = owner.lookup("urn:item").unwrap().unwrap();
    assert_ne!(
        root_id, owner_id,
        "the regression requires distinct dictionary IDs"
    );
    drop(owner);
    for (object, tail) in [
        ("<urn:item>", ""),
        ("?item", "GRAPH <urn:items> { ?item <urn:title> ?title }"),
    ] {
        let query = json!({"query":format!("SELECT ?s ?p ?o WHERE {{ GRAPH <urn:app> {{
            ?s <https://schema.org/parentItem> {object} . ?s ?p ?o }} {tail} }}"),
            "verbose":true});
        let expected = request(f.legacy.clone(), query.clone(), "", Some("named_bearer")).await;
        assert_eq!(expected.0, StatusCode::OK);
        assert_eq!(
            serde_json::from_slice::<JsonValue>(&expected.1).unwrap()["count"],
            6
        );
        let actual = request(f.state.clone(), query, "", Some("named_bearer")).await;
        assert_eq!(actual, expected, "{tail}");
    }
}
#[tokio::test]
async fn legacy_and_composed_answers_have_identical_bytes() {
    let f = fx(false);
    for query in [
        "SELECT ?o WHERE { GRAPH <urn:app> { <urn:s> <urn:p> ?o } }",
        "ASK { GRAPH <urn:app> { <urn:s> <urn:p> ?o } }",
        "CONSTRUCT { <urn:s> <urn:p> ?o } WHERE { GRAPH <urn:app> { <urn:s> <urn:p> ?o } }",
    ] {
        for accept in [
            "",
            "*/*",
            "application/json",
            "application/sparql-results+json",
            "application/n-triples",
        ] {
            let input = json!({"query":query,"verbose":true});
            let expected = request(
                f.legacy.clone(),
                input.clone(),
                accept,
                Some("named_bearer"),
            )
            .await;
            let actual = request(f.state.clone(), input, accept, Some("named_bearer")).await;
            assert_eq!(actual, expected, "{query}: {accept}");
        }
    }
    let input = json!({"query":"SELECT ?s WHERE {?s ?p ?o}"});
    assert_eq!(
        request(f.state, input.clone(), "", Some("named_bearer")).await,
        request(
            Arc::new(StoreHandle::writer_only(Store::open_in_memory().unwrap())),
            input,
            "",
            None
        )
        .await
    );
}
#[tokio::test]
async fn anonymous_and_scoped_authority_cannot_compose() {
    let f = fx(false);
    for class in [None, Some("scoped_named_bearer")] {
        assert_eq!(
            request(
                f.state.clone(),
                json!({"query":"ASK { GRAPH <urn:app> {?s ?p ?o} }"}),
                "",
                class
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
}
#[tokio::test]
async fn revocation_before_publication_denies_buffered_answer() {
    let f = fx(true);
    assert_eq!(
        request(
            f.state,
            json!({"query":"ASK { GRAPH <urn:app> {?s ?p ?o} }"}),
            "",
            Some("named_bearer")
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert!(std::fs::read_to_string(f.registry).unwrap().contains("[]"));
}
#[tokio::test]
async fn unsupported_composed_modes_and_unbounded_graph_variables_refuse() {
    let f = fx(false);
    for key in ["tx", "valid_at", "federated", "execution_profile"] {
        let mut input = json!({"query":"ASK { GRAPH <urn:app> {?s ?p ?o} }"});
        input[key] = json!(true);
        assert_eq!(
            request(f.state.clone(), input, "", Some("named_bearer"))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        request(
            f.state,
            json!({"query":"SELECT ?g WHERE {GRAPH ?g {?s ?p ?o}}"}),
            "",
            Some("named_bearer")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}
#[tokio::test]
async fn unavailable_member_is_incomplete_not_empty_success() {
    let f = fx(false);
    let owner = f._dir.path().join("application.db");
    let missing = f._dir.path().join("application.unavailable");
    std::fs::rename(&owner, &missing).unwrap();
    let (status, body) = request(
        f.state.clone(),
        json!({"query":"SELECT ?s ?p ?o WHERE { GRAPH <urn:app> {
            ?s <https://schema.org/parentItem> <urn:item> . ?s ?p ?o } }"}),
        "",
        Some("named_bearer"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&body).unwrap()["outcome"],
        "incomplete-read"
    );
    std::fs::rename(missing, owner).unwrap();
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn busy_root_writer_does_not_refuse_composed_vocabulary_read() {
    let f = fx(false);
    quipu::rdf::ingest_rdf_to_graph(
        &mut f.state.writer.lock(),
        &b"<urn:vocabulary> <urn:p> \"committed\" ."[..],
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
        0,
    )
    .unwrap();
    let _writer = f.state.writer.lock();
    let input = json!({"query":
        "SELECT ?o WHERE { <urn:vocabulary> <urn:p> ?o . GRAPH <urn:app> { ?s ?p ?v } }"});
    let replies = futures::future::join_all(
        (0..20).map(|_| request(f.state.clone(), input.clone(), "", Some("named_bearer"))),
    )
    .await;
    for (status, body) in replies {
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let answer: JsonValue = serde_json::from_slice(&body).unwrap();
        assert!(answer["count"].as_u64().unwrap() > 0);
        assert!(
            answer["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["o"] == "committed")
        );
    }
}

#[tokio::test]
async fn substring_contract_composes_complete_owner_indexes() {
    let f = fx_indexed(false, Some(2));
    for needle in ["answer", "later"] {
        let input = json!({"query":format!("SELECT ?s FROM <urn:quipu:graph:root> FROM <urn:app> FROM <urn:ephemeral> WHERE {{ ?s <urn:p> ?v FILTER(isLiteral(?v) && sameTerm(?v, STR(?v)) && CONTAINS(LCASE(STR(?v)), \"{needle}\")) }} ORDER BY ?s"), "verbose":true});
        let (status, headers, body) = contract_request(
            f.state.clone(),
            input.clone(),
            "",
            Some("named_bearer"),
            Some("v6"),
        )
        .await;
        let (expected_status, expected_headers, expected_body) = contract_request(
            f.legacy.clone(),
            input,
            "",
            Some("named_bearer"),
            Some("v6"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        assert_eq!(status, expected_status);
        assert_eq!(headers["x-quipu-substring-index"], "v6");
        assert_eq!(
            headers["x-quipu-substring-index"],
            expected_headers["x-quipu-substring-index"]
        );
        assert_eq!(body, expected_body);
        assert!(String::from_utf8_lossy(&body).contains("urn:later"));
    }
}
#[tokio::test]
async fn substring_contract_refuses_missing_and_incomplete_owner_indexes() {
    for index in [0, 1, 3] {
        let f = fx_indexed(false, Some(index));
        let (status, headers, body) = contract_request(
            f.state,
            json!({"query":"SELECT ?s FROM <urn:app> WHERE {?s ?p ?v}"}),
            "",
            Some("named_bearer"),
            Some("v6"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!headers.contains_key("x-quipu-substring-index"));
        assert!(
            String::from_utf8_lossy(&body)
                .contains("supported complete substring index is not ready")
        );
    }
}

#[tokio::test]
async fn composed_substring_contract_keeps_version_and_current_local_limits() {
    let f = fx_indexed(false, Some(2));
    let input = json!({"query":"SELECT ?s FROM <urn:app> WHERE {?s ?p ?v}"});
    let (status, headers, _) = contract_request(
        f.state.clone(),
        input.clone(),
        "",
        Some("named_bearer"),
        Some("v5"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!headers.contains_key("x-quipu-substring-index"));
    for (key, value) in [
        ("tx", json!(1)),
        ("valid_at", json!("2026-01-01T00:00:00Z")),
        ("federated", json!(true)),
    ] {
        let mut input = input.clone();
        input[key] = value;
        let (status, headers, _) =
            contract_request(f.state.clone(), input, "", Some("named_bearer"), Some("v6")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!headers.contains_key("x-quipu-substring-index"));
    }
}

// aegis-5yfe D2: the middleware attaches no identity to an ordinary /query
// read, so the composed handler must authenticate the caller's bearer itself.
// Ruling B: named and legacy shared bearers carry; anything else is denied.
#[tokio::test]
async fn composed_query_authenticates_bearer_when_middleware_attached_none() {
    let f = fx(false);
    let query = json!({"query":"SELECT ?o WHERE { GRAPH <urn:app> { ?s ?p ?o } }"});
    let (legacy_status, legacy_body) =
        request(f.legacy.clone(), query.clone(), "", Some("named_bearer")).await;
    assert_eq!(legacy_status, StatusCode::OK);
    for bearer in ["test-reader", "test-shared"] {
        let (status, body) = send(f.state.clone(), query.clone(), "", None, Some(bearer)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{bearer}: {}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(body, legacy_body, "{bearer}");
    }
    for bearer in [None, Some("not-a-credential")] {
        let (status, _) = send(f.state.clone(), query.clone(), "", None, bearer).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{bearer:?}");
    }
}

#[path = "history_tests.rs"]
mod history_tests;

#[path = "acceptance_tests.rs"]
mod acceptance_tests;

#[path = "graph_variable_tests.rs"]
mod graph_variable_tests;

#[path = "github_tests.rs"]
mod github_tests;

#[path = "ingress_isolation_tests.rs"]
mod ingress_isolation_tests;

#[path = "phase_tests.rs"]
mod phase_tests;

#[path = "named_reader_tests.rs"]
mod named_reader_tests;

#[path = "local_reader_tests.rs"]
mod local_reader_tests;

#[path = "owner_stream_tests.rs"]
mod owner_stream_tests;

#[path = "owner_copy_tests.rs"]
mod owner_copy_tests;
