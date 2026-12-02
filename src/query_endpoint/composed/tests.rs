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
    _dir: tempfile::TempDir,
    state: SharedStore,
    legacy: SharedStore,
    registry: std::path::PathBuf,
}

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
    fx_with_history(barrier, false)
}

fn fx_with_history(barrier: bool, history: bool) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = adopted(&root, "legacy");
    source.graph_create(GRAPH).unwrap();
    source.graph_create(ITEMS).unwrap();
    source.graph_create("urn:other").unwrap();
    let mut routed = adopted(&root, "application");
    routed.graph_create(GRAPH).unwrap();
    write(&mut routed, GRAPH);
    write_data(&mut routed, GRAPH, COMMENTS);
    write_data(&mut routed, ITEMS, "<urn:item> <urn:title> \"Lab item\" .");
    drop(routed);
    let path = root.join("application.db");
    let tmp = root.join("respaced.db");
    quipu::store::respace::respace_file(&path, &tmp, 3).unwrap();
    std::fs::rename(tmp, &path).unwrap();
    Store::adopt(path.to_str().unwrap()).unwrap();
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
    let mut other = adopted(&root, "other");
    write(&mut other, "urn:other");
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
            vec![
                GraphSet {
                    owner: pin(&routed, "application", GRAPH),
                    graphs: vec![GRAPH.into(), ITEMS.into()],
                },
                GraphSet {
                    owner: pin(&other, "other", "urn:other"),
                    graphs: vec!["urn:other".into()],
                },
            ],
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
    source.fence_routed_graph("urn:other", 1, 1).unwrap();
    let admission = ComposedReadAdmission::for_graph_sets(
        catalog.clone(),
        1024,
        3,
        1,
        ComposedReadReservation {
            runtime_bytes: 16 << 20,
            view_bytes: 16 << 20,
            query_bytes: 32 << 20,
            max_response_bytes: 1 << 20,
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
    let other_owner = GraphSetOwner::prepare(
        catalog.clone(),
        &root,
        "urn:other",
        other,
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    let router = GraphSetRouter::admit(catalog, &source, vec![owner, other_owner]).unwrap();
    let state = Arc::new(StoreHandle::writer_only(source));
    let dataset = GraphSetDataset::from_router(
        &router,
        &root,
        state.clone(),
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    let registry_path = root.join("registry.json");
    std::fs::write(&registry_path, registry()).unwrap();
    let auth = quipu::config::ServerConfig {
        crew_credentials_file: Some(registry_path.to_string_lossy().into()),
        auth_token: Some("test-shared".into()),
        ..Default::default()
    };
    let revoke_path = registry_path.clone();
    let serving = Serving {
        dataset,
        admission,
        timeout: Duration::from_secs(10),
        auth,
        before_recheck: barrier.then(|| {
            Arc::new(move || {
                std::fs::write(&revoke_path, "{\"version\":1,\"credentials\":[]}").unwrap();
            }) as Arc<dyn Fn() + Send + Sync>
        }),
    };
    state.central_reads.set(Arc::new(serving)).ok().unwrap();
    let mut legacy = Store::open_in_memory().unwrap();
    write(&mut legacy, GRAPH);
    write_data(&mut legacy, GRAPH, COMMENTS);
    write_data(&mut legacy, ITEMS, "<urn:item> <urn:title> \"Lab item\" .");
    Fx {
        _dir: dir,
        state,
        legacy: Arc::new(StoreHandle::writer_only(legacy)),
        registry: registry_path,
    }
}
async fn request(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    class: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let identity = class.map(|class| quipu::transaction_auth::Identity {
        principal: "urn:reader".into(),
        credential_id: Some("reader".into()),
        auth_class: class.into(),
        attestation: Default::default(),
    });
    // An anonymous caller sends no credential at all.
    let bearer = class.map(|_| "test-reader");
    send(state, input, accept, identity, bearer).await
}

/// `identity` is what the auth middleware attached; ordinary `/query` reads
/// are classified `NotRequired` and attach none (aegis-5yfe D2).
async fn send(
    state: SharedStore,
    input: JsonValue,
    accept: &str,
    identity: Option<quipu::transaction_auth::Identity>,
    bearer: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let app = Router::new()
        .route("/query", post(crate::query_endpoint::query_post_http))
        .with_state(state);
    let mut builder = Request::post("/query")
        .header("content-type", "application/json")
        .header("accept", accept);
    if let Some(bearer) = bearer {
        builder = builder.header("authorization", format!("Bearer {bearer}"));
    }
    let response = crate::auth::run_identified(
        identity,
        app.oneshot(builder.body(Body::from(input.to_string())).unwrap()),
    )
    .await
    .unwrap();
    (
        response.status(),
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
// Deliberately occupy the borrowed legacy writer so strict capture must refuse.
#[allow(clippy::await_holding_lock)]
async fn unavailable_member_is_incomplete_not_empty_success() {
    let f = fx(false);
    let _writer = f.state.writer.lock();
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
