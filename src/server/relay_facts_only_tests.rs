//! A relay that does not request shape history, against a graph-scoped source
//! that does not allow it. Every hop is real HTTP under the real bearer policy.
use super::*;
use crate::relay::{Relay, finite};
use axum::response::Response;
use quipu::read_authorization::profile::{ScopedReadConfig, ScopedReplicationConfig};
use quipu::read_authorization::{OwnerReadPolicy, ReadGrant, ReadOperation};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt as _;

const OTHER: &str = "urn:graph:other";
const TOKEN: &str = "scoped-relay-fixture";
const OWNER: &str = "urn:owner";

/// A signing source with shapes, items in two graphs and a grant for BOARD only.
struct Scoped {
    dir: tempfile::TempDir,
    master: SharedStore,
    key: String,
    url: String,
    authority: OwnerReadPolicy,
    grant: ReadGrant,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Scoped {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn signing(store: &mut Store) -> String {
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let identity = quipu::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    );
    let key = identity.public_key_hex();
    store.set_signing_identity(Arc::new(identity));
    key
}

/// A graph-scoped replication profile in `dir`: [`TOKEN`] in the file `bearer`
/// may replicate BOARD only.
fn access(dir: &std::path::Path) -> (quipu::config::ServerConfig, OwnerReadPolicy, ReadGrant) {
    use quipu::read_authorization::profile::ShapeScope::{Graph, StoreWide};
    let path = |name: &str| dir.join(name).display().to_string();
    let (policy, registry, bearer) = (path("policy.db"), path("registry.json"), path("bearer"));
    let mut authority = OwnerReadPolicy::open(&policy, OWNER).unwrap();
    let grant = ReadGrant {
        store_wide_shapes: Default::default(),
        version: 1,
        id: "urn:grant".into(),
        principal: "urn:relay".into(),
        graphs: [BOARD.to_string()].into(),
        operations: [ReadOperation::Replicate].into(),
        valid_from: 1,
        valid_until: quipu::time::epoch_secs() + 3600,
        max_offline_seconds: 60,
        issuer: OWNER.into(),
        revision: 1,
        revoked: false,
    };
    authority.apply(&grant, "fixture").unwrap();
    let digest = format!("{:x}", Sha256::digest(TOKEN.as_bytes()));
    let credentials = json!({"version": 1, "credentials": [{"credential_id": "relay",
        "principal": "urn:relay", "audience": "quipu", "token_sha256": digest}]});
    std::fs::write(&registry, credentials.to_string()).unwrap();
    std::fs::write(&bearer, TOKEN).unwrap();
    std::fs::set_permissions(&bearer, std::fs::Permissions::from_mode(0o600)).unwrap();
    let config = quipu::config::ServerConfig {
        auth_token: Some("writer".into()),
        scoped_replication: Some(ScopedReplicationConfig {
            shape_scopes: [
                ("rules".into(), Graph(BOARD.into())),
                ("foreign".into(), Graph(OTHER.into())),
                ("shared".into(), StoreWide),
                ("withheld".into(), StoreWide),
            ]
            .into(),
            credentials_file: registry,
            policy: ScopedReadConfig {
                policy_path: policy,
                owner: OWNER.into(),
            },
        }),
        ..Default::default()
    };
    (config, authority, grant)
}

impl Scoped {
    async fn new() -> Self {
        Self::configured(false).await
    }

    async fn configured(enabled: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (config, authority, grant) = access(dir.path());
        let mut store = Store::open_in_memory().unwrap();
        write(&mut store, "urn:item:1", "one");
        let datum = Datum {
            entity: store.intern("urn:item:other").unwrap(),
            attribute: store.intern("urn:p:title").unwrap(),
            value: Value::Str("other".into()),
            valid_from: T.into(),
            valid_to: None,
            op: Op::Assert,
        };
        let other = store.graph_create(OTHER).unwrap();
        store
            .transact_to_graph(&[datum], T, None, None, other)
            .unwrap();
        store
            .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", T)
            .unwrap();
        let key = signing(&mut store);
        let master: SharedStore = Arc::new(StoreHandle::writer_only(store));

        let policy = crate::auth::bearer_policy(&config);
        let app = crate::auth_guard::layer(
            crate::publication::acquisition_routes().with_state(master.clone()),
            crate::auth_guard::Config {
                auth_policy: if enabled {
                    policy.with_scoped_shapes()
                } else {
                    policy
                },
                session_keys: Default::default(),
                attest_store: master.clone(),
                replica_config: None,
                read_only: false,
                is_relay: false,
                scoped_enabled: false,
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            dir,
            master,
            key,
            url,
            authority,
            grant,
            task,
        }
    }

    fn config(&self, graph: &str, request_shapes: Option<bool>) -> quipu::config::RelayConfig {
        let mut value = json!({
            "upstream_url": self.url, "upstream_key": self.key, "graphs": [graph],
            "upstream_store_id": self.master.read().store_id().unwrap(),
            "upstream_credential_file": self.dir.path().join("bearer"),
            "max_staleness_ms": 60_000,
        });
        if let Some(shapes) = request_shapes {
            value["request_shapes"] = json!(shapes);
        }
        serde_json::from_value(value).unwrap()
    }

    /// A relay opened from configuration, exactly as the server opens one.
    fn relay(&self, graph: &str, request_shapes: Option<bool>) -> (SharedStore, Arc<Relay>) {
        let mut store = Store::open_in_memory().unwrap();
        signing(&mut store);
        let relay = crate::relay::open(&store, &self.config(graph, request_shapes)).unwrap();
        let mut handle = StoreHandle::writer_only(store);
        handle.relay = Some(relay.clone());
        (Arc::new(handle), relay)
    }
}

async fn finite_run(store: &SharedStore, relay: &Arc<Relay>, args: &str) -> (bool, Json) {
    let args: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
    let limits = finite::parse(&args, true).unwrap().unwrap();
    let summary = finite::run(store, relay, limits).await;
    (summary.success(), serde_json::to_value(&summary).unwrap())
}

fn facts(store: &SharedStore, graph: &str) -> usize {
    let read = store.read();
    let Some(g) = read.registered_graph_id(graph).unwrap() else {
        return 0;
    };
    read.current_facts_in_graph(g).unwrap().len()
}

async fn read(store: &SharedStore, graph: &str, require: Option<&str>) -> Response {
    let mut headers = axum::http::HeaderMap::new();
    if let Some(revision) = require {
        headers.insert("x-quipu-require-shapes-revision", revision.parse().unwrap());
    }
    let query = format!("SELECT ?s FROM <{graph}> WHERE {{ ?s ?p ?o }}");
    crate::query(
        State(store.clone()),
        headers,
        axum::Json(json!({"query": query})),
    )
    .await
    .unwrap()
}

async fn body(response: Response) -> Json {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// Wait until `/replica/ready` answers `reason` (`None`: ready).
async fn ready(store: &SharedStore, reason: Option<&str>) -> Json {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let answer = body(crate::replica::ready(State(store.clone())).await).await;
        if answer["reason"].as_str() == reason {
            return answer;
        }
        assert!(Instant::now() < deadline, "wanted {reason:?}: {answer}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scoped_source_refuses_the_default_and_serves_the_facts_only_relay() {
    let source = Scoped::new().await;
    let run = async |graph: &str, shapes: Option<bool>| {
        let (store, relay) = source.relay(graph, shapes);
        let (success, summary) = finite_run(&store, &relay, "--max-duration 3s").await;
        (store, relay, success, summary)
    };
    let (default, explicit, facts_only, ungranted) = tokio::join!(
        run(BOARD, None),
        run(BOARD, Some(true)),
        run(BOARD, Some(false)),
        run(OTHER, Some(false)),
    );

    // Default: the source answers 403 to the shapes request, so nothing lands.
    // The setting widens nothing: a graph outside the grant is refused too.
    for (graph, (store, relay, success, summary)) in
        [(BOARD, default), (BOARD, explicit), (OTHER, ungranted)]
    {
        assert!(!success, "{summary}");
        assert_eq!(summary["committed_tx"], 0);
        assert!(relay.freshness().coverage.is_none());
        assert_eq!(facts(&store, graph), 0);
    }

    // The setting copies exactly the granted graph, and no shapes.
    let (store, _, success, summary) = facts_only;
    assert!(success, "{summary}");
    assert_eq!(summary["committed_tx"], 1);
    assert_eq!(facts(&store, BOARD), 1);
    assert_eq!(facts(&store, OTHER), 0);
    assert!(store.read().list_shapes().unwrap().is_empty());
    assert!(!source.master.read().list_shapes().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_facts_only_relay_serves_reads_but_never_claims_shape_coverage() {
    let mut source = Scoped::new().await;
    let (store, relay) = source.relay(BOARD, Some(false));
    let follow = crate::relay::start(store.clone(), relay.clone());
    let answer = ready(&store, None).await;
    assert_eq!(answer["ready"], true);
    assert!(answer["shapes_revision"].is_null(), "{answer}");

    let response = read(&store, BOARD, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-quipu-shapes-revision"], "unknown");
    assert_ne!(response.headers()["x-quipu-replica-source-tx"], "unknown");
    assert_eq!(body(response).await["count"], 1);
    assert_eq!(
        read(&store, OTHER, None).await.status(),
        StatusCode::FORBIDDEN
    );

    // A reader that needs a revision is refused, whatever it asks for.
    for revision in ["unknown", "", &"ab".repeat(32)] {
        let response = read(&store, BOARD, Some(revision)).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{revision:?}");
        assert_eq!(body(response).await["reason"], "shapes_revision_mismatch");
    }

    // A child that asks this relay for shapes is never sent coverage.
    let child = StreamRequest {
        graphs: vec![BOARD.into()],
        context_graphs: vec![],
        since: 0,
        expected_log_epoch: None,
        expected_store_id: source.master.read().store_id().unwrap(),
    };
    let response = super::super::open_stream(State(store.clone()), axum::Json(child), true).await;
    if response.status() == StatusCode::OK {
        let mut events = Events {
            bytes: response.into_body().into_data_stream(),
            buffer: String::new(),
        };
        while let Some((event, _)) = events.next(Duration::from_secs(5)).await {
            assert_ne!(event, quipu::replicate_wire::event::COVERAGE);
        }
    }

    // Withdrawing the grant stops delivery: the covered snapshot stays
    // readable, its age is unknown and the relay is no longer ready.
    source.grant.revoked = true;
    source.grant.revision += 1;
    source.authority.apply(&source.grant, "withdrawn").unwrap();
    write(&mut source.master.lock(), "urn:item:2", "after withdrawal");
    source.master.commit_wake.send_replace(());
    ready(&store, Some("staleness_unknown")).await;
    let response = read(&store, BOARD, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-quipu-relay-staleness-ms"], "unknown");
    assert_eq!(body(response).await["count"], 1);
    follow.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scoped_shapes_obey_both_switches_and_revocation() {
    let mut source = Scoped::configured(true).await;
    for name in ["foreign", "shared", "withheld", "unclassified"] {
        source
            .master
            .lock()
            .load_shapes(name, &format!("<urn:{name}> <urn:p> <urn:b> ."), T)
            .unwrap();
    }
    source.grant.store_wide_shapes = ["shared".into(), "foreign".into()].into();
    source.grant.revision += 1;
    source.authority.apply(&source.grant, "named").unwrap();
    let (facts_only, relay) = source.relay(BOARD, Some(false));
    let facts_task = crate::relay::start(facts_only.clone(), relay);
    assert!(ready(&facts_only, None).await["shapes_revision"].is_null());
    assert!(facts_only.read().list_shapes().unwrap().is_empty());
    facts_task.abort();

    let (store, relay) = source.relay(BOARD, Some(true));
    let follow = crate::relay::start(store.clone(), relay.clone());
    let answer = ready(&store, None).await;
    let pin = answer["shapes_revision"].as_str().unwrap();
    let names = || {
        store
            .read()
            .list_shapes()
            .unwrap()
            .into_iter()
            .map(|r| r.0)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(names(), ["rules".to_owned(), "shared".to_owned()].into());
    assert_eq!(
        read(&store, BOARD, Some(pin)).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        read(&store, OTHER, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        read(&store, BOARD, Some(&"ab".repeat(32))).await.status(),
        StatusCode::CONFLICT
    );
    source
        .master
        .lock()
        .load_shapes(
            "foreign",
            "<urn:q> <urn:p> <urn:new> .",
            "2026-10-27T00:00:00Z",
        )
        .unwrap();
    relay.fresh_proof(Duration::from_secs(5)).await.unwrap();
    assert_eq!(ready(&store, None).await["shapes_revision"], pin);
    source.grant.revoked = true;
    source.grant.revision += 1;
    source.authority.apply(&source.grant, "withdrawn").unwrap();
    write(&mut source.master.lock(), "urn:next", "after withdrawal");
    source.master.commit_wake.send_replace(());
    ready(&store, Some("shapes_revision_unknown")).await;
    for required in [None, Some(pin)] {
        let response = read(&store, BOARD, required).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let data = body(response).await;
        assert_eq!(data["reason"], "shapes_revision_unknown");
        assert!(data.get("rows").is_none());
    }
    assert_eq!(facts(&store, BOARD), 1);
    assert_eq!(names().len(), 2);
    follow.abort();
    let _ = follow.await;
    // A new applier on the old copy cannot recover proof from the stored rows.
    let restarted = crate::relay::open(&store.read(), &source.config(BOARD, Some(true))).unwrap();
    assert_eq!(
        restarted.ready(&store.read()).status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-quipu-require-shapes-revision", pin.parse().unwrap());
    let response = restarted
        .query(
            &store.read(),
            &json!({"query":"SELECT * FROM <urn:graph:board> WHERE { ?s ?p ?o }"}),
            &headers,
            |_| panic!("read from stale copy"),
        )
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body(response).await["reason"], "shapes_revision_unknown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editing_a_granted_shared_shape_invalidates_the_old_pin() {
    let mut source = Scoped::configured(true).await;
    source
        .master
        .lock()
        .load_shapes("shared", "<urn:shared> <urn:p> <urn:before> .", T)
        .unwrap();
    source.grant.store_wide_shapes = ["shared".into()].into();
    source.grant.revision += 1;
    source.authority.apply(&source.grant, "named").unwrap();

    let (store, relay) = source.relay(BOARD, Some(true));
    let follow = crate::relay::start(store.clone(), relay.clone());
    let initial = ready(&store, None).await;
    let old = initial["shapes_revision"].as_str().unwrap();
    let response = read(&store, BOARD, Some(old)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-quipu-shapes-revision"], old);
    assert_eq!(body(response).await["count"], 1);

    // Keep the grant fixed and advance the watermark past the shape edit.
    let head = {
        let mut master = source.master.lock();
        master
            .load_shapes(
                "shared",
                "<urn:shared> <urn:p> <urn:after> .",
                "2026-10-27T00:00:00Z",
            )
            .unwrap();
        write(&mut master, "urn:item:2", "two");
        master.latest_tx_id().unwrap()
    };
    source.master.commit_wake.send_replace(());
    assert!(relay.fresh_proof(Duration::from_secs(5)).await.unwrap() >= head);
    let refreshed = ready(&store, None).await;
    let current = refreshed["shapes_revision"].as_str().unwrap();
    assert_ne!(current, old);

    let response = read(&store, BOARD, Some(old)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(response.headers()["x-quipu-shapes-revision"], current);
    let error = body(response).await;
    assert_eq!(error["reason"], "shapes_revision_mismatch");
    assert!(error.get("rows").is_none(), "{error}");

    let response = read(&store, BOARD, Some(current)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-quipu-shapes-revision"], current);
    assert_eq!(body(response).await["count"], 2);
    assert_eq!(
        read(&store, OTHER, Some(current)).await.status(),
        StatusCode::FORBIDDEN
    );
    follow.abort();
    let _ = follow.await;
}

#[path = "relay_late_child_tests.rs"]
mod late_child;
