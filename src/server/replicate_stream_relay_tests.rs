//! A relay end to end (shared-applier-api.md §6): master -> relay -> leaf,
//! each hop over the stream routes. The relay follows the master through the
//! shared applier and serves the leaf in the master's numbering, signed with
//! its own key; a leaf challenge is bounded only by a fresh upstream proof.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::{extract::State, http::StatusCode};
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use quipu::applier::{Applier, Outcome};
use quipu::replicate_source::StreamRequest;
use quipu::store::Store;
use ring::signature::Ed25519KeyPair;

use super::super::{ChallengeRequest, challenge, stream};
use super::{BOARD, Events, board, source, write};
use crate::relay::{Relay, Upstream};
use crate::{SharedStore, StoreHandle};

/// The master reached through its route handlers, in process.
struct InProcess {
    master: SharedStore,
    /// While false, challenges are accepted but never reach the master: the
    /// upstream answers nothing, as when its session is down.
    answering: Arc<AtomicBool>,
    opens: Arc<AtomicUsize>,
    pause_coverage: Arc<AtomicBool>,
    held: Arc<tokio::sync::Notify>,
}

impl Upstream for InProcess {
    fn open(
        &self,
        request: StreamRequest,
    ) -> BoxFuture<'static, Option<BoxStream<'static, String>>> {
        let master = self.master.clone();
        let pause = self.pause_coverage.clone();
        let held = self.held.clone();
        self.opens.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let response =
                super::super::open_stream(State(master), axum::Json(request), true).await;
            if response.status() != StatusCode::OK {
                return None;
            }
            let body = response.into_body().into_data_stream();
            Some(
                body.take_while(|chunk| futures::future::ready(chunk.is_ok()))
                    .map(|chunk| String::from_utf8(chunk.unwrap().to_vec()).unwrap())
                    .then(move |chunk| {
                        let pause = pause.clone();
                        let held = held.clone();
                        async move {
                            if chunk.contains(quipu::replicate_wire::event::COVERAGE)
                                && pause.load(Ordering::SeqCst)
                            {
                                held.notify_one();
                                while pause.load(Ordering::SeqCst) {
                                    tokio::time::sleep(Duration::from_millis(1)).await;
                                }
                            }
                            chunk
                        }
                    })
                    .boxed(),
            )
        })
    }

    fn challenge(&self, session: String, nonce: [u8; 16]) -> BoxFuture<'static, bool> {
        let answering = self.answering.load(Ordering::SeqCst);
        Box::pin(async move {
            if !answering {
                return true;
            }
            let response = challenge(axum::Json(ChallengeRequest {
                session,
                nonce: hex::encode(nonce),
            }))
            .await;
            response.status() == StatusCode::ACCEPTED
        })
    }
}

struct Tree {
    master: SharedStore,
    relay: SharedStore,
    relay_key: String,
    master_id: String,
    answering: Arc<AtomicBool>,
    opens: Arc<AtomicUsize>,
    pause_coverage: Arc<AtomicBool>,
    held: Arc<tokio::sync::Notify>,
    _follow: tokio::task::JoinHandle<()>,
}

impl Tree {
    fn new() -> Self {
        let (master, master_key) = source(true);
        Self::build(master, &master_key, None)
    }

    /// The relay reaches the master over real HTTP, as a deployment does.
    async fn over_http() -> Self {
        Self::over_http_authenticated(None).await
    }

    async fn over_http_authenticated(file: Option<std::path::PathBuf>) -> Self {
        let (master, master_key) = source(true);
        let app = axum::Router::new()
            .route(
                "/replicate/stream",
                axum::routing::post(super::super::http_stream),
            )
            .route("/replicate/challenge", axum::routing::post(challenge))
            .with_state(master.clone());
        let app = if file.is_some() {
            use axum::response::IntoResponse;
            let policy = quipu::http_auth::BearerPolicy::new(
                Some("private-relay-tree-fixture".into()),
                None,
                None,
                1,
            )
            .unwrap();
            app.layer(axum::middleware::from_fn(
                move |request: axum::extract::Request, next: axum::middleware::Next| {
                    let policy = policy.clone();
                    async move {
                        let result = quipu::http_auth::authorize_http_bearers(
                            request.uri().path(),
                            request.method().as_str(),
                            false,
                            &policy,
                            request
                                .headers()
                                .get("authorization")
                                .and_then(|v| v.to_str().ok()),
                            2,
                        );
                        if result.decision != quipu::http_auth::AccessDecision::Allow {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        next.run(request).await
                    }
                },
            ))
        } else {
            app
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self::build(
            master,
            &master_key,
            Some(crate::relay::HttpUpstream::new(url, file).unwrap()),
        )
    }

    fn build(
        master: SharedStore,
        master_key: &str,
        http: Option<crate::relay::HttpUpstream>,
    ) -> Self {
        Self::with_limit(master, master_key, http, None)
    }

    fn with_limit(
        master: SharedStore,
        master_key: &str,
        http: Option<crate::relay::HttpUpstream>,
        limit: Option<u64>,
    ) -> Self {
        Self::scoped(master, master_key, http, limit, vec![BOARD.to_string()])
    }

    fn scoped(
        master: SharedStore,
        master_key: &str,
        http: Option<crate::relay::HttpUpstream>,
        limit: Option<u64>,
        graphs: Vec<String>,
    ) -> Self {
        let master_id = master.read().store_id().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        crate::base::apply_search(&mut store, &Default::default());
        store.search_config_mut().parallel = false;
        let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let identity = quipu::signing::SigningIdentity::new(
            Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
            "quipu",
        );
        let relay_key = identity.public_key_hex();
        store.set_signing_identity(Arc::new(identity));
        let answering = Arc::new(AtomicBool::new(true));
        let opens = Arc::new(AtomicUsize::new(0));
        let pause_coverage = Arc::new(AtomicBool::new(false));
        let held = Arc::new(tokio::sync::Notify::new());
        let upstream: Arc<dyn Upstream> = match http {
            Some(upstream) => Arc::new(upstream),
            None => Arc::new(InProcess {
                master: master.clone(),
                answering: answering.clone(),
                opens: opens.clone(),
                pause_coverage: pause_coverage.clone(),
                held: held.clone(),
            }),
        };
        let mut relay = Relay::new(
            &store,
            graphs,
            Vec::new(),
            master_id.clone(),
            master_key,
            upstream,
        )
        .unwrap();
        relay.max_staleness_ms = limit;
        let relay = Arc::new(relay);
        let mut handle = StoreHandle::writer_only(store);
        handle.relay = Some(relay.clone());
        let shared: SharedStore = Arc::new(handle);
        let follow = crate::relay::start(shared.clone(), relay);
        Self {
            master,
            relay: shared,
            relay_key,
            master_id,
            answering,
            opens,
            pause_coverage,
            held,
            _follow: follow,
        }
    }

    fn request(&self, graphs: &[&str]) -> StreamRequest {
        serde_json::from_value(serde_json::json!({
            "graphs": graphs, "since": 0, "expected_store_id": self.master_id,
        }))
        .unwrap()
    }

    async fn leaf(&self) -> Leaf {
        self.leaf_with_shapes(false).await
    }

    async fn leaf_with_shapes(&self, shapes: bool) -> Leaf {
        let response = super::super::open_stream(
            State(self.relay.clone()),
            axum::Json(self.request(&[BOARD])),
            shapes,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let store = Store::open_in_memory().unwrap();
        let mut applier = Applier::open(&store).unwrap();
        let scope = quipu::asof_share::scope_digest(&[BOARD.to_string()], &[]);
        if shapes {
            applier
                .bind_relay(&store, &self.master_id, &self.relay_key, &scope)
                .unwrap();
        }
        // The leaf pins its RELAY's key, never the master's.
        applier.trust_stream(&self.relay_key, &scope);
        Leaf {
            store,
            applier,
            events: Events {
                bytes: response.into_body().into_data_stream(),
                buffer: String::new(),
            },
            clock: Instant::now(),
        }
    }

    /// Wait until the relay holds verified upstream coverage.
    async fn relay_covered(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(relay) = &self.relay.relay
                && relay.freshness().coverage.is_some()
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the relay never reached coverage"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

struct Leaf {
    store: Store,
    applier: Applier,
    events: Events,
    clock: Instant,
}

impl Leaf {
    fn now(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap()
    }

    async fn until(
        &mut self,
        within: Duration,
        until: impl Fn(&Outcome) -> bool,
    ) -> Option<Outcome> {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            let (event, data) = self.events.next(left).await?;
            let now = self.now();
            let outcome = self
                .applier
                .apply_frame(&mut self.store, &event, &data, now)
                .unwrap();
            if until(&outcome) {
                return Some(outcome);
            }
        }
    }

    async fn covers(&mut self, head: i64) -> bool {
        self.until(
            Duration::from_secs(5),
            |o| matches!(o, Outcome::CoverageAdvanced { watermark } if *watermark == head),
        )
        .await
        .is_some()
    }

    /// Challenge the relay; the proof outcome, if one arrives within `within`.
    async fn challenge(&mut self, nonce: [u8; 16], within: Duration) -> Option<Outcome> {
        let session = self.applier.session().unwrap().to_string();
        let sent = self.now();
        self.applier.challenge(&session, nonce, sent).unwrap();
        let response = challenge(axum::Json(ChallengeRequest {
            session,
            nonce: hex::encode(nonce),
        }))
        .await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        self.until(within, |o| matches!(o, Outcome::ProofAccepted { .. }))
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leaf_behind_a_relay_tracks_the_master_within_five_seconds() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let mut leaf = tree.leaf().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(
        leaf.covers(head).await,
        "the leaf never covered the master's head"
    );
    assert_eq!(board(&leaf.store), board(&tree.master.read()));

    // A new master commit crosses both hops within 5 s.
    let committed = Instant::now();
    write(&mut tree.master.lock(), "urn:item:3", "three");
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(
        leaf.covers(head).await,
        "the new commit did not reach the leaf"
    );
    assert!(committed.elapsed() < Duration::from_secs(5));
    assert_eq!(board(&leaf.store), board(&tree.master.read()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leaf_challenge_is_bounded_only_by_a_fresh_upstream_proof() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let mut leaf = tree.leaf().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(leaf.covers(head).await);

    // With the upstream answering, the leaf's challenge is proven.
    let proof = leaf.challenge([0x11; 16], Duration::from_secs(5)).await;
    assert!(
        matches!(proof, Some(Outcome::ProofAccepted { .. })),
        "{proof:?}"
    );
    assert!(leaf.applier.freshness(leaf.now()).within(5_000));

    // The upstream stops answering. The relay still holds its earlier proof,
    // but that proof predates this challenge, so it bounds nothing.
    tree.answering.store(false, Ordering::SeqCst);
    let unanswered = leaf
        .challenge([0x22; 16], Duration::from_millis(1_500))
        .await;
    assert_eq!(unanswered, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_route_refuses_a_child_scope_outside_its_own() {
    let tree = Tree::new();
    write_other(&mut tree.master.lock());
    tree.relay_covered().await;
    // The relay HOLDS the other graph, but it is not in the relay's scope.
    write_other(&mut tree.relay.lock());
    let wider = tree.request(&[BOARD, OTHER]);
    let response = stream(State(tree.relay.clone()), axum::Json(wider)).await;
    assert!(response.status().is_client_error(), "{}", response.status());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_leaves_share_one_master_stream() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    let mut leaves = Vec::new();
    for _ in 0..3 {
        leaves.push(tree.leaf().await);
    }
    for leaf in &mut leaves {
        assert!(leaf.covers(head).await);
        assert_eq!(board(&leaf.store), board(&tree.master.read()));
    }
    assert_eq!(tree.opens.load(Ordering::SeqCst), 1);
}

const OTHER: &str = "urn:graph:other";

fn write_other(store: &mut Store) {
    let datum = quipu::store::Datum {
        entity: store.intern("urn:item:o").unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: quipu::types::Value::Str("other".into()),
        valid_from: super::T.into(),
        valid_to: None,
        op: quipu::types::Op::Assert,
    };
    let g = store.graph_create(OTHER).unwrap();
    store
        .transact_to_graph(&[datum], super::T, None, None, g)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_follows_its_upstream_over_http() {
    let tree = Tree::over_http().await;
    tree.relay_covered().await;
    let mut leaf = tree.leaf().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(leaf.covers(head).await);
    write(&mut tree.master.lock(), "urn:item:3", "three");
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(
        leaf.covers(head).await,
        "the commit did not cross the HTTP hop"
    );
    assert_eq!(board(&leaf.store), board(&tree.master.read()));
    // The upstream challenge travels over HTTP too.
    let proof = leaf.challenge([0x33; 16], Duration::from_secs(5)).await;
    assert!(
        matches!(proof, Some(Outcome::ProofAccepted { .. })),
        "{proof:?}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protected_http_source_replicates_and_proves_freshness_through_relay() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("credential");
    std::fs::write(&file, "private-relay-tree-fixture\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let tree = Tree::over_http_authenticated(Some(file)).await;
    tree.relay_covered().await;
    let mut leaf = tree.leaf().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(leaf.covers(head).await);
    write(
        &mut tree.master.lock(),
        "urn:item:authenticated",
        "authenticated",
    );
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(leaf.covers(head).await);
    assert_eq!(board(&leaf.store), board(&tree.master.read()));
    let proof = leaf.challenge([0x47; 16], Duration::from_secs(5)).await;
    assert!(
        matches!(proof, Some(Outcome::ProofAccepted { .. })),
        "{proof:?}"
    );
}

async fn read(tree: &Tree, query: &str, min: Option<i64>) -> axum::response::Response {
    let mut headers = axum::http::HeaderMap::new();
    if let Some(n) = min {
        headers.insert("x-quipu-min-source-tx", n.into());
    }
    crate::query(
        State(tree.relay.clone()),
        headers,
        axum::Json(serde_json::json!({"query":query})),
    )
    .await
    .unwrap()
}

async fn body(response: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

const SELECT: &str = "SELECT ?s FROM <urn:graph:board> WHERE { ?s <urn:p:title> ?v }";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_query_checks_signed_coverage_even_for_filtered_transactions() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let head = tree.master.read().latest_tx_id().unwrap();
    let response = read(&tree, SELECT, Some(head + 1)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        response.headers()["x-quipu-replica-source-tx"],
        head.to_string()
    );
    assert_eq!(response.headers()["x-quipu-replica-source-time"], super::T);
    assert_eq!(response.headers()["x-quipu-relay-staleness-ms"], "unknown");
    assert_eq!(
        body(response).await,
        serde_json::json!({"reason":"min_source_tx_not_covered","source_tx":head})
    );
    for q in [
        "SELECT * WHERE { ?s ?p ?o }",
        "SELECT * FROM <urn:other> WHERE { ?s ?p ?o }",
        "SELECT * FROM <urn:graph:board> FROM <urn:other> WHERE { ?s ?p ?o }",
        "SELECT * FROM <urn:graph:board> WHERE { GRAPH ?g { ?s ?p ?o } }",
        "ASK FROM <urn:graph:board> { FILTER EXISTS { GRAPH <urn:other> { ?s ?p ?o } } }",
        "ASK FROM <urn:graph:board> { SERVICE <urn:remote> { ?s ?p ?o } }",
    ] {
        let response = read(&tree, q, None).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{q}");
        assert!(body(response).await.get("rows").is_none());
    }
    write_other(&mut tree.master.lock());
    let next = tree.master.read().latest_tx_id().unwrap();
    assert!(next > head);
    let relay = tree.relay.relay.as_ref().unwrap();
    assert!(relay.fresh_proof(Duration::from_secs(5)).await.unwrap() >= next);
    let response = read(&tree, SELECT, Some(next)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["x-quipu-replica-source-tx"],
        next.to_string()
    );
    assert_eq!(response.headers()["x-quipu-replica-source-time"], super::T);
    assert_eq!(body(response).await["count"], 2);
    write(&mut tree.master.lock(), "urn:item:3", "three");
    let next = tree.master.read().latest_tx_id().unwrap();
    assert!(relay.fresh_proof(Duration::from_secs(5)).await.unwrap() >= next);
    assert_eq!(
        body(read(&tree, SELECT, Some(next)).await).await["count"],
        3
    );
}

async fn read_input(tree: &Tree, input: serde_json::Value) -> axum::response::Response {
    crate::query(
        State(tree.relay.clone()),
        axum::http::HeaderMap::new(),
        axum::Json(input),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_query_admits_only_allowlisted_request_fields() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let select = "SELECT ?s WHERE { ?s <urn:p:title> ?v }";
    let base = serde_json::json!({"query":select,"graph":"urn:graph:board"});
    let mut allowed = base.clone();
    for (field, value) in [
        ("verbose", serde_json::json!(true)),
        ("row_labels", serde_json::json!(true)),
        ("limit", serde_json::json!(10)),
    ] {
        allowed[field] = value;
    }
    for input in [base.clone(), allowed, serde_json::json!({"query":SELECT})] {
        let response = read_input(&tree, input.clone()).await;
        assert_eq!(response.status(), StatusCode::OK, "{input}");
        assert_eq!(body(response).await["count"], 2, "{input}");
    }
    // Each of these widens the admitted dataset or pins relay-local numbering.
    for (field, value) in [
        ("include_kinds", serde_json::json!(["context"])),
        ("tx", serde_json::json!(1)),
        ("entailment", serde_json::json!("rdfs")),
        ("valid_at", serde_json::json!(super::T)),
        ("fork", serde_json::json!("f")),
        ("federated", serde_json::json!(false)),
        ("execution_profile", serde_json::json!(true)),
    ] {
        let mut input = base.clone();
        input[field] = value;
        let response = read_input(&tree, input).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{field}");
        let body = body(response).await;
        assert_eq!(body["reason"], "unsupported_relay_field", "{field}");
        assert!(body["error"].as_str().unwrap().contains(field), "{body}");
        assert!(body.get("rows").is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_readiness_needs_a_current_challenge() {
    let (master, key) = source(true);
    let tree = Tree::with_limit(master, &key, None, Some(500));
    tree.relay_covered().await;
    let ready = || crate::replica::ready(State(tree.relay.clone()));
    tokio::time::timeout(Duration::from_secs(5), async {
        while ready().await.status() != StatusCode::OK {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    tree.answering.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(850)).await;
    let stale = ready().await;
    assert_eq!(stale.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body(stale).await["reason"], "max_staleness_exceeded");
    assert_eq!(read(&tree, SELECT, None).await.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_refuses_an_ended_epoch_and_unknown_age_is_never_ready() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let ready = || crate::replica::ready(State(tree.relay.clone()));
    let response = ready().await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body(response).await["reason"], "staleness_unknown");
    tree.master.lock().mint_log_epoch("test epoch").unwrap();
    tree.master.commit_wake.send_replace(());
    tokio::time::timeout(Duration::from_secs(5), async {
        while body(ready().await).await["reason"] != "rebuild" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        read(&tree, SELECT, None).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

fn finite_fixture(wrong_key: bool) -> (SharedStore, Arc<Relay>) {
    let (master, key) = source(true);
    let id = master.read().store_id().unwrap();
    let store = Store::open_in_memory().unwrap();
    let key = if wrong_key { "aa".repeat(32) } else { key };
    let upstream = InProcess {
        master,
        answering: Arc::new(AtomicBool::new(true)),
        opens: Arc::new(AtomicUsize::new(0)),
        pause_coverage: Default::default(),
        held: Default::default(),
    };
    let relay = Relay::new(
        &store,
        vec![BOARD.to_owned()],
        Vec::new(),
        id,
        &key,
        Arc::new(upstream),
    )
    .unwrap();
    (Arc::new(StoreHandle::writer_only(store)), Arc::new(relay))
}

fn finite_args(args: &str) -> Vec<String> {
    args.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn finite_flags_are_opt_in_and_validate_limits() {
    use crate::relay::finite::parse;
    assert!(
        parse(&finite_args("quipu-server --bind localhost:1234"), true)
            .unwrap()
            .is_none()
    );
    for args in [
        "--max-tx 0",
        "--max-duration",
        "--max-duration 3d",
        "--max-tx -1",
        "--max-tx 1 --max-tx 2",
    ] {
        assert!(parse(&finite_args(args), true).is_err());
    }
    assert!(parse(&finite_args("--max-duration 30m"), false).is_err());
}

#[tokio::test]
async fn finite_max_tx_counts_only_commits_and_requires_proof() {
    use crate::relay::finite::{parse, run};
    let (store, relay) = finite_fixture(false);
    let args = finite_args("--max-tx 1 --max-duration 5s");
    let summary = run(&store, &relay, parse(&args, true).unwrap().unwrap()).await;
    let json = serde_json::to_value(&summary).unwrap();
    assert_eq!(json["stop_reason"], "max_tx");
    assert_eq!(json["committed_tx"], 1);
    assert_eq!(json["first_source_tx"], json["last_source_tx"]);
    assert_eq!(json["refused_frames"], 0);
    assert_eq!(json["session_closed"], true);
    assert_eq!(json["nonce"].as_str().unwrap().len(), 32);
    assert!(json["started_at"].is_string() && json["ended_at"].is_string());
    assert!(json["duration_ms"].is_u64());
    assert_eq!(summary.success(), json["bounded"].as_bool().unwrap());
}

#[tokio::test]
async fn finite_duration_stops_idle_stream_with_fresh_nonce() {
    use crate::relay::finite::{parse, run};
    let (store, relay) = finite_fixture(false);
    let args = finite_args("--max-duration=2s");
    let mut previous = serde_json::Value::Null;
    for count in [2, 0] {
        let summary = run(&store, &relay, parse(&args, true).unwrap().unwrap()).await;
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["stop_reason"], "max_duration");
        assert_eq!(json["committed_tx"], count);
        assert_ne!(json["nonce"], previous);
        assert!(summary.success(), "{json}");
        previous = json["nonce"].clone();
        assert!(!relay.freshness().bounded);
    }
}

#[tokio::test]
async fn finite_refusal_stops_with_failure() {
    use crate::relay::finite::{parse, run};
    let (store, relay) = finite_fixture(true);
    let args = finite_args("--max-duration 5s --exit-on-refusal");
    let summary = run(&store, &relay, parse(&args, true).unwrap().unwrap()).await;
    assert!(!summary.success());
    let json = serde_json::to_value(summary).unwrap();
    assert_eq!(json["stop_reason"], "refused");
    assert_eq!(json["refused_frames"], 1);
    assert_eq!(json["committed_tx"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_shapes_queries_pin_revision_and_refuse_local_drift() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let response = read(&tree, SELECT, None).await;
    let old = response.headers()["x-quipu-shapes-revision"].clone();
    let pinned = |revision| async {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-quipu-require-shapes-revision", revision);
        crate::query(
            State(tree.relay.clone()),
            headers,
            axum::Json(serde_json::json!({"query":SELECT})),
        )
        .await
        .unwrap()
    };
    assert_eq!(pinned(old.clone()).await.status(), StatusCode::OK);
    tree.master
        .lock()
        .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", super::T)
        .unwrap();
    tree.relay
        .relay
        .as_ref()
        .unwrap()
        .fresh_proof(Duration::from_secs(5))
        .await
        .unwrap();
    let response = pinned(old).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let new = response.headers()["x-quipu-shapes-revision"].clone();
    assert_eq!(body(response).await["reason"], "shapes_revision_mismatch");
    assert_eq!(pinned(new.clone()).await.status(), StatusCode::OK);
    tree.relay.lock().remove_shapes("rules").unwrap();
    let response = pinned(new).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body(response).await["reason"], "shapes_revision_unknown");
}

#[path = "relay_keyword_tests.rs"]
mod keyword;

#[path = "relay_local_tests.rs"]
mod local;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_during_fact_delivery_keeps_the_verified_shape_pin() {
    let (master, key) = source(true);
    master
        .lock()
        .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", super::T)
        .unwrap();
    let tree = Tree::with_limit(master, &key, None, Some(60_000));
    tree.relay_covered().await;
    let relay = tree.relay.relay.as_ref().unwrap();
    relay.fresh_proof(Duration::from_secs(5)).await.unwrap();
    let ready = || crate::replica::ready(State(tree.relay.clone()));
    let before = body(ready().await).await;
    assert_eq!(before["ready"], true);
    tree.pause_coverage.store(true, Ordering::SeqCst);
    write(&mut tree.master.lock(), "urn:next", "next");
    tree.master.commit_wake.send_replace(());
    tokio::time::timeout(Duration::from_secs(5), tree.held.notified())
        .await
        .unwrap();
    let (during, ()) = tokio::join!(ready(), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        tree.pause_coverage.store(false, Ordering::SeqCst);
    });
    let status = during.status();
    let answer = body(during).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(before["shapes_revision"], answer["shapes_revision"]);
    relay.fresh_proof(Duration::from_secs(5)).await.unwrap();
    let after = body(ready().await).await;
    assert_eq!(
        after["source_tx"],
        tree.master.read().latest_tx_id().unwrap()
    );
    assert_eq!(before["shapes_revision"], after["shapes_revision"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn epoch_transition_reaches_a_leaf_requesting_shapes() {
    let tree = Tree::new();
    tree.relay_covered().await;
    let mut leaf = tree.leaf_with_shapes(true).await;
    let head = tree.master.read().latest_tx_id().unwrap();
    assert!(leaf.covers(head).await);
    assert!(
        leaf.applier
            .relay_shapes_revision(&leaf.store)
            .unwrap()
            .is_some()
    );

    tree.master.lock().mint_log_epoch("replace log").unwrap();
    tree.master.commit_wake.send_replace(());
    let result = leaf
        .until(Duration::from_secs(5), |o| {
            matches!(o, Outcome::Rebootstrap { .. })
        })
        .await;
    assert!(
        matches!(result, Some(Outcome::Rebootstrap { reason }) if reason.contains("ended its log epoch"))
    );
    assert_eq!(leaf.applier.progress().unwrap().source_tx, head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn epoch_transition_while_offline_requires_a_signed_rebuild() {
    let mut tree = Tree::over_http().await;
    tree.relay_covered().await;
    tree._follow.abort();
    let _ = (&mut tree._follow).await;
    let head = tree.master.read().latest_tx_id().unwrap();
    tree.master
        .lock()
        .mint_log_epoch("replace while offline")
        .unwrap();
    write(&mut tree.master.lock(), "urn:item:3", "three");
    let relay = tree.relay.relay.clone().unwrap();
    let task = crate::relay::start(tree.relay.clone(), relay);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    let ready = crate::replica::ready(State(tree.relay.clone())).await;
    assert_eq!(body(ready).await["reason"], "rebuild");
    let (_, cursor, _) = quipu::applier::map::position(&tree.relay.read())
        .unwrap()
        .unwrap();
    assert_eq!(cursor, head);
}
