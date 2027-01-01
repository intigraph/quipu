//! A child that asks its relay only after the relay recorded the end of its
//! source's log. Source, relay and leaf are three file stores, each served by
//! its own runtime over real HTTP. Stopping a node closes its connections, as a
//! stopped process does, and starting it again reopens its store.
use super::*;
use quipu::config::{RelayConfig, ServerConfig};
use quipu::replicate_wire::{Signed, event, message, verify};
use quipu::signing::SigningIdentity;
use std::net::SocketAddr;

const LIMIT_MS: u64 = 2_000;

fn new_identity() -> Arc<SigningIdentity> {
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    Arc::new(SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    ))
}

/// What one running node holds; dropping it stops the node.
struct Running {
    runtime: Option<tokio::runtime::Runtime>,
    shared: Option<SharedStore>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.take();
        let runtime = self.runtime.take().unwrap();
        runtime.shutdown_timeout(Duration::from_secs(10));
    }
}

/// Serve `app` at `address` on its own runtime.
fn serve(address: &mut SocketAddr, app: axum::Router) -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(*address))
        .unwrap();
    *address = listener.local_addr().unwrap();
    runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });
    runtime
}

struct Node {
    dir: tempfile::TempDir,
    identity: Arc<SigningIdentity>,
    address: SocketAddr,
    upstream: Option<RelayConfig>,
    access: Option<ServerConfig>,
    running: Option<Running>,
}

impl Node {
    fn new(upstream: Option<RelayConfig>) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            identity: new_identity(),
            address: "127.0.0.1:0".parse().unwrap(),
            upstream,
            access: None,
            running: None,
        }
    }

    /// The source: two items in BOARD, and a shape.
    fn source() -> Self {
        let mut node = Self::new(None);
        let mut store = node.open();
        // The last transaction is a fact, so the head is also a child's cursor.
        store
            .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", T)
            .unwrap();
        write(&mut store, "urn:item:1", "one");
        write(&mut store, "urn:item:2", "two");
        drop(store);
        node.start();
        node
    }

    /// A relay below `self` that asks for shapes, as is the default.
    fn child(&self, store_id: &str) -> Self {
        self.child_of(store_id, &[BOARD])
    }

    fn child_of(&self, store_id: &str, graphs: &[&str]) -> Self {
        Self::new(Some(
            serde_json::from_value(json!({
                "upstream_url": self.url(), "upstream_key": self.identity.public_key_hex(),
                "upstream_store_id": store_id, "graphs": graphs,
                "max_staleness_ms": LIMIT_MS,
            }))
            .unwrap(),
        ))
    }

    fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The node's store file, opened as its server opens it.
    fn open(&self) -> Store {
        Store::open(self.path().to_str().unwrap()).unwrap()
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("store.db")
    }

    fn start(&mut self) {
        assert!(self.running.is_none());
        let path = self.path();
        let path = path.to_str().unwrap();
        let mut store = self.open();
        store.set_signing_identity(self.identity.clone());
        let relay = self
            .upstream
            .as_ref()
            .map(|config| crate::relay::open(&store, config).unwrap());
        let readers = crate::ReadPool::open(path, &store, 2);
        let mut handle = StoreHandle::serving(store, readers, path, Default::default());
        handle.relay = relay.clone();
        let shared: SharedStore = Arc::new(handle);
        let policy = crate::auth::bearer_policy(&self.access.clone().unwrap_or_default());
        let routes = crate::publication::acquisition_routes()
            .route("/replica/ready", axum::routing::get(crate::replica::ready))
            .with_state(shared.clone());
        let app = crate::auth_guard::layer(
            routes,
            crate::auth_guard::Config {
                auth_policy: policy,
                session_keys: Default::default(),
                attest_store: shared.clone(),
                replica_config: None,
                read_only: false,
                is_relay: relay.is_some(),
                scoped_enabled: false,
            },
        );
        let runtime = serve(&mut self.address, app);
        if let Some(relay) = relay {
            let _context = runtime.enter();
            crate::relay::start(shared.clone(), relay);
        }
        self.running = Some(Running {
            runtime: Some(runtime),
            shared: Some(shared),
        });
    }

    fn stop(&mut self) {
        drop(self.running.take().expect("the node runs"));
    }

    fn shared(&self) -> &SharedStore {
        self.running.as_ref().unwrap().shared.as_ref().unwrap()
    }

    /// Wake the producers now instead of at their next heartbeat.
    fn wake(&self) {
        self.shared().commit_wake.send_replace(());
    }

    /// `GET /replica/ready`: `ready`, or the reason why not.
    fn state(&self) -> String {
        let response = match ureq::get(&format!("{}/replica/ready", self.url())).call() {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(error) => panic!("no answer from the node: {error}"),
        };
        let answer: Json = serde_json::from_str(&response.into_string().unwrap()).unwrap();
        answer["reason"].as_str().unwrap_or("ready").to_owned()
    }

    fn wait(&self, wanted: &str) {
        self.wait_while(wanted, || ());
    }

    fn wait_while(&self, wanted: &str, step: impl Fn()) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            step();
            let state = self.state();
            if state == wanted {
                return;
            }
            assert!(Instant::now() < deadline, "wanted {wanted}, still {state}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Start a new log epoch, and commit in it.
fn new_epoch(store: &mut Store) {
    store.mint_log_epoch("replace log").unwrap();
    write(store, "urn:item:3", "three");
}

struct Chain {
    source: Node,
    relay: Node,
    leaf: Node,
    store_id: String,
    /// The epoch every store follows at first, and the head in it.
    epoch: String,
    head: i64,
}

impl Chain {
    fn new() -> Self {
        Self::with_access(None)
    }

    /// Three running stores, the leaf ready behind the relay.
    fn with_access(access: Option<(ServerConfig, std::path::PathBuf)>) -> Self {
        let source = Node::source();
        let (store_id, epoch, head) = {
            let read = source.shared().read();
            (
                read.store_id().unwrap(),
                read.log_epoch().unwrap(),
                read.latest_tx_id().unwrap(),
            )
        };
        let mut relay = source.child(&store_id);
        let bearer = access.map(|(config, bearer)| {
            relay.access = Some(config);
            bearer
        });
        relay.start();
        relay.wait("ready");
        let mut leaf = relay.child(&store_id);
        if let Some(bearer) = bearer {
            let config = leaf.upstream.as_mut().unwrap();
            config.upstream_credential_file = Some(bearer.display().to_string());
            config.request_shapes = false;
        }
        leaf.start();
        leaf.wait("ready");
        Self {
            source,
            relay,
            leaf,
            store_id,
            epoch,
            head,
        }
    }

    /// Stop the source until the leaf has lost its verified stream too.
    fn long_outage(&mut self) {
        self.source.stop();
        self.relay.wait("shapes_revision_unknown");
        // Both hops retry every 2 s. Keep them out of step, or the leaf can be
        // connected at the moment the relay learns of the end.
        std::thread::sleep(Duration::from_secs(1));
        self.leaf
            .wait_while("shapes_revision_unknown", || self.relay.wake());
    }

    /// The live source starts a new epoch and the relay records the signed end.
    fn end_at_relay(&self) {
        new_epoch(&mut self.source.shared().lock());
        self.source.wake();
        self.relay.wait("rebuild");
    }

    /// The leaf kept its cursor and took nothing of the new epoch.
    fn leaf_took_no_data(&self) {
        let read = self.leaf.shared().read();
        let (source, cursor, _) = quipu::applier::map::position(&read).unwrap().unwrap();
        assert_eq!((source.log_epoch, cursor), (self.epoch.clone(), self.head));
        drop(read);
        assert_eq!(facts(self.leaf.shared(), BOARD), 2);
    }

    /// The request of a child that holds the epoch the relay followed.
    fn old_child(&self) -> Json {
        json!({"graphs": [BOARD], "since": self.head,
               "expected_store_id": self.store_id, "expected_log_epoch": self.epoch})
    }

    fn ask(&self, body: &Json) -> (u16, Vec<(String, String)>) {
        self.ask_as(body, true, None)
    }

    /// One stream request to the relay: the status, and every frame until the
    /// relay closes the stream.
    fn ask_as(
        &self,
        body: &Json,
        shapes: bool,
        token: Option<&str>,
    ) -> (u16, Vec<(String, String)>) {
        let mut request = ureq::post(&format!("{}/replicate/stream", self.relay.url()))
            .timeout(Duration::from_secs(10))
            .set("Content-Type", "application/json");
        if shapes {
            request = request.set("X-Quipu-Shapes", "v1");
        }
        if let Some(token) = token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        match request.send_string(&body.to_string()) {
            Ok(response) => {
                let status = response.status();
                let text = response.into_string().expect("the relay closes the stream");
                (status, crate::relay::SseParser::default().push(&text))
            }
            Err(ureq::Error::Status(status, _)) => (status, Vec::new()),
            Err(error) => panic!("no answer from the relay: {error}"),
        }
    }

    /// The answer is one opening and one end, both signed by the relay's key
    /// for the ended epoch, and nothing else.
    fn assert_only_the_end(&self, (status, frames): (u16, Vec<(String, String)>), since: i64) {
        assert_eq!(status, 200);
        let names: Vec<_> = frames.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, [event::SESSION, event::CONTROL]);
        let key = self.relay.identity.public_key_hex();
        let scope = quipu::asof_share::scope_digest(&[BOARD.to_string()], &[]);
        let open: Json = serde_json::from_str(&frames[0].1).unwrap();
        let end: Json = serde_json::from_str(&frames[1].1).unwrap();
        let session = open["session"].as_str().unwrap();
        assert_eq!(end["kind"], "epoch_end");
        for frame in [&open, &end] {
            assert_eq!(frame["source"]["store_id"], self.store_id);
            assert_eq!(frame["source"]["log_epoch"], self.epoch);
        }
        assert!(verify(
            &key,
            &Signed::Session {
                session,
                store_id: &self.store_id,
                log_epoch: &self.epoch,
                scope: &scope,
                since,
            },
            open["signature"].as_str().unwrap()
        ));
        assert!(verify(
            &key,
            &Signed::Control {
                session,
                store_id: &self.store_id,
                log_epoch: &self.epoch,
                scope: &scope,
                frame_seq: 1,
                kind: "epoch_end",
                reason: end["reason"].as_str().unwrap(),
            },
            end["signature"].as_str().unwrap()
        ));
    }
}

#[test]
fn a_long_source_outage_with_a_new_epoch_reaches_the_leaf_as_rebuild() {
    let mut chain = Chain::new();
    chain.long_outage();
    new_epoch(&mut chain.source.open());
    chain.source.start();
    // The relay learns it from the signed opening of the new epoch.
    chain.relay.wait("rebuild");
    chain.leaf.wait("rebuild");
    chain.leaf_took_no_data();
}

#[test]
fn a_leaf_started_after_the_epoch_change_reports_rebuild() {
    let mut chain = Chain::new();
    chain.leaf.stop();
    chain.end_at_relay();
    chain.leaf.start();
    chain.leaf.wait("rebuild");
    chain.leaf_took_no_data();
}

#[test]
fn a_restarted_relay_still_passes_the_end_it_recorded() {
    // Learned from the live signed end, then from a signed opening.
    for outage in [false, true] {
        let mut chain = Chain::new();
        if outage {
            chain.long_outage();
            chain.leaf.stop();
            new_epoch(&mut chain.source.open());
            chain.source.start();
            chain.relay.wait("rebuild");
        } else {
            chain.leaf.stop();
            chain.end_at_relay();
        }
        // The source stays down, so the relay has only what it recorded.
        chain.source.stop();
        chain.relay.stop();
        chain.relay.start();
        chain.leaf.start();
        chain.leaf.wait("rebuild");
        chain.leaf_took_no_data();
    }
}

#[test]
fn a_connected_leaf_and_a_short_outage_keep_their_behaviour() {
    let mut chain = Chain::new();
    chain.source.stop();
    chain.source.start();
    write(&mut chain.source.shared().lock(), "urn:item:3", "three");
    chain.source.wake();
    let deadline = Instant::now() + Duration::from_secs(20);
    while facts(chain.leaf.shared(), BOARD) != 3 {
        assert!(Instant::now() < deadline, "the leaf never resumed");
        std::thread::sleep(Duration::from_millis(50));
    }
    chain.leaf.wait("ready");

    chain
        .source
        .shared()
        .lock()
        .mint_log_epoch("replace log")
        .unwrap();
    chain.source.wake();
    chain.leaf.wait("rebuild");
    assert_eq!(facts(chain.leaf.shared(), BOARD), 3);
}

const ROOT: &str = quipu::asof_share::ROOT;

/// A chain whose relay follows ROOT and BOARD and whose leaf follows ROOT only.
/// ROOT holds no row, so the leaf has verified coverage and nothing applied.
fn chain_with_an_empty_leaf(shapes: bool) -> Chain {
    let mut chain = Chain::new();
    chain.leaf.stop();
    chain.relay.stop();
    chain.relay = chain.source.child_of(&chain.store_id, &[ROOT, BOARD]);
    chain.relay.start();
    chain.relay.wait("ready");
    chain.leaf = chain.relay.child_of(&chain.store_id, &[ROOT]);
    chain.leaf.upstream.as_mut().unwrap().request_shapes = shapes;
    chain.leaf.start();
    chain.leaf.wait("ready");
    assert_eq!(chain.empty_leaf_holds(), (chain.epoch.clone(), chain.head));
    chain
}

impl Chain {
    /// The epoch and watermark of the leaf's coverage. It applied nothing.
    fn empty_leaf_holds(&self) -> (String, i64) {
        let store = self.leaf.open();
        assert!(quipu::applier::map::position(&store).unwrap().is_none());
        drop(store);
        let conn = rusqlite::Connection::open(self.leaf.path()).unwrap();
        conn.query_row(
            "SELECT log_epoch, watermark FROM replica_coverage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }
}

#[test]
fn a_leaf_without_rows_in_its_scope_learns_the_end_it_missed() {
    for (shapes, restart) in [(true, false), (true, true), (false, false)] {
        let mut chain = chain_with_an_empty_leaf(shapes);
        chain.leaf.stop();
        chain.end_at_relay();
        if restart {
            // Only what the relay recorded is left.
            chain.source.stop();
            chain.relay.stop();
            chain.relay.start();
        }
        chain.leaf.start();
        chain.leaf.wait("rebuild");
        assert_eq!(chain.empty_leaf_holds(), (chain.epoch.clone(), chain.head));
    }
}

#[test]
fn a_leaf_without_rows_learns_the_end_after_a_long_source_outage() {
    let mut chain = chain_with_an_empty_leaf(true);
    chain.long_outage();
    new_epoch(&mut chain.source.open());
    chain.source.start();
    chain.relay.wait("rebuild");
    chain.leaf.wait("rebuild");
    assert_eq!(chain.empty_leaf_holds(), (chain.epoch.clone(), chain.head));
}

#[test]
fn a_leaf_without_rows_resumes_in_the_same_epoch_and_takes_its_first_row() {
    let mut chain = chain_with_an_empty_leaf(true);
    chain.leaf.stop();
    chain.leaf.start();
    chain.leaf.wait("ready");
    {
        let mut store = chain.source.shared().lock();
        let row = Datum {
            entity: store.intern("urn:item:root").unwrap(),
            attribute: store.intern("urn:p:title").unwrap(),
            value: Value::Str("first".into()),
            valid_from: T.into(),
            valid_to: None,
            op: Op::Assert,
        };
        store.transact(&[row], T, None, None).unwrap();
    }
    chain.source.wake();
    let deadline = Instant::now() + Duration::from_secs(20);
    while quipu::applier::map::position(&chain.leaf.shared().read())
        .unwrap()
        .is_none()
    {
        assert!(Instant::now() < deadline, "the leaf never took the row");
        std::thread::sleep(Duration::from_millis(50));
    }
    chain.leaf.wait("ready");
}

/// Status of one stream request to the relay, which may keep the stream open.
fn status(chain: &Chain, body: &Json) -> u16 {
    let sent = ureq::post(&format!("{}/replicate/stream", chain.relay.url()))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());
    match sent {
        Ok(response) => response.status(),
        Err(ureq::Error::Status(status, _)) => status,
        Err(error) => panic!("no answer from the relay: {error}"),
    }
}

#[test]
fn a_live_relay_serves_a_child_that_names_no_epoch_and_refuses_a_wrong_one() {
    let chain = Chain::new();
    let named = chain.old_child();
    let mut unnamed = named.clone();
    unnamed
        .as_object_mut()
        .unwrap()
        .remove("expected_log_epoch");
    let mut wrong = named.clone();
    wrong["expected_log_epoch"] = json!("urn:uuid:unknown");
    let mut ahead = unnamed.clone();
    ahead["since"] = json!(chain.head + 100);
    for (body, want) in [(&named, 200), (&unnamed, 200), (&wrong, 400), (&ahead, 400)] {
        assert_eq!(status(&chain, body), want, "{body}");
    }
    // Once the relay's source ended its log, a child that names no epoch is
    // refused: the relay cannot tell which epoch its cursor belongs to.
    chain.end_at_relay();
    assert_eq!(chain.ask(&unnamed), (400, vec![]));
}

#[test]
fn an_ended_relay_answers_only_a_child_of_the_ended_epoch() {
    let chain = Chain::new();
    chain.end_at_relay();
    let old = chain.old_child();
    chain.assert_only_the_end(chain.ask(&old), chain.head);
    chain.assert_only_the_end(chain.ask_as(&old, false, None), chain.head);
    // The end holds for every cursor of the epoch.
    let mut start = old.clone();
    start["since"] = json!(0);
    chain.assert_only_the_end(chain.ask(&start), 0);

    let current = chain.source.shared().read().log_epoch().unwrap();
    for (field, value) in [
        ("expected_log_epoch", json!(current)),
        ("expected_log_epoch", json!("urn:uuid:unknown")),
        ("expected_log_epoch", Json::Null),
        ("expected_store_id", json!("urn:uuid:another-store")),
        ("graphs", json!([OTHER])),
        ("graphs", json!([BOARD, OTHER])),
        ("since", json!(-1)),
    ] {
        let mut body = old.clone();
        body[field] = value;
        assert_eq!(chain.ask(&body), (400, vec![]), "{body}");
    }
    // A new child has no epoch to end.
    start["expected_log_epoch"] = Json::Null;
    assert_eq!(chain.ask(&start), (400, vec![]));
}

/// Frames as `key` signs them for one session of BOARD.
struct Forge<'a> {
    key: &'a SigningIdentity,
    store_id: &'a str,
    epoch: &'a str,
}

impl Forge<'_> {
    fn source(&self) -> Json {
        json!({"store_id": self.store_id, "log_epoch": self.epoch})
    }

    fn session(&self, since: i64) -> String {
        let scope = quipu::asof_share::scope_digest(&[BOARD.to_string()], &[]);
        let signature = self.key.sign(&message(&Signed::Session {
            session: "fake",
            store_id: self.store_id,
            log_epoch: self.epoch,
            scope: &scope,
            since,
        }));
        let data = json!({"session": "fake", "frame_seq": 0, "source": self.source(),
                          "scope": scope, "since": since, "signature": signature});
        format!("event: {}\ndata: {data}\n\n", event::SESSION)
    }

    fn control(&self, kind: &str) -> String {
        let scope = quipu::asof_share::scope_digest(&[BOARD.to_string()], &[]);
        let signature = self.key.sign(&message(&Signed::Control {
            session: "fake",
            store_id: self.store_id,
            log_epoch: self.epoch,
            scope: &scope,
            frame_seq: 1,
            kind,
            reason: "fake",
        }));
        let data = json!({"session": "fake", "frame_seq": 1, "source": self.source(),
                          "kind": kind, "reason": "fake", "signature": signature});
        format!("event: {}\ndata: {data}\n\n", event::CONTROL)
    }
}

/// Replace the source with a server that answers every stream with `frames`,
/// and wait until the relay has read them at least twice or has stopped.
fn impostor(chain: &mut Chain, frames: String) -> tokio::runtime::Runtime {
    chain.source.stop();
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = opens.clone();
    let app = axum::Router::new().route(
        "/replicate/stream",
        axum::routing::post(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let frames = frames.clone();
            async move { ([("content-type", "text/event-stream")], frames) }
        }),
    );
    let runtime = serve(&mut chain.source.address, app);
    let deadline = Instant::now() + Duration::from_secs(20);
    while opens.load(std::sync::atomic::Ordering::SeqCst) < 2 && chain.relay.state() != "rebuild" {
        assert!(Instant::now() < deadline, "the relay never read the frames");
        std::thread::sleep(Duration::from_millis(50));
    }
    runtime
}

#[test]
fn a_forged_end_is_neither_believed_nor_passed_on() {
    let stranger = new_identity();
    // A wrongly signed opening of a new epoch; then a wrongly signed end.
    for opening in [true, false] {
        let mut chain = Chain::new();
        chain.leaf.stop();
        let forge = |key, epoch| Forge {
            key,
            store_id: &chain.store_id,
            epoch,
        };
        let frames = if opening {
            forge(&stranger, "urn:uuid:new").session(0)
        } else {
            let genuine = forge(&chain.source.identity, &chain.epoch);
            genuine.session(chain.head) + &forge(&stranger, &chain.epoch).control("epoch_end")
        };
        let _impostor = impostor(&mut chain, frames);
        assert_eq!(chain.relay.state(), "shapes_revision_unknown");
        let (status, frames) = chain.ask(&chain.old_child());
        assert_eq!(status, 200, "the relay's epoch goes on");
        assert!(
            frames.iter().all(|(name, _)| name == event::SESSION),
            "{frames:?}"
        );
        chain.leaf.start();
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(chain.leaf.state(), "shapes_revision_unknown");
    }
}

#[test]
fn a_relay_that_stopped_without_a_signed_epoch_end_passes_none_on() {
    for case in ["another store", "unsigned transaction", "tx_too_large"] {
        let mut chain = Chain::new();
        chain.leaf.stop();
        let genuine = Forge {
            key: &chain.source.identity,
            store_id: &chain.store_id,
            epoch: &chain.epoch,
        };
        let frames = match case {
            "another store" => Forge {
                store_id: "urn:uuid:another-store",
                ..genuine
            }
            .session(0),
            "unsigned transaction" => {
                let data = json!({"session": "fake", "frame_seq": 1, "source_tx": chain.head + 1,
                    "source": {"store_id": chain.store_id, "log_epoch": "urn:uuid:new"},
                    "records": []});
                format!(
                    "{}event: {}\ndata: {data}\n\n",
                    genuine.session(chain.head),
                    event::TX
                )
            }
            kind => genuine.session(chain.head) + &genuine.control(kind),
        };
        let _impostor = impostor(&mut chain, frames);
        // The relay itself needs a rebuild, but holds no signed epoch end.
        chain.relay.wait("rebuild");
        assert_eq!(chain.ask(&chain.old_child()), (400, vec![]), "{case}");
    }
}

#[test]
fn a_child_without_the_right_gets_no_end() {
    let dir = tempfile::tempdir().unwrap();
    let (config, mut authority, mut grant) = access(dir.path());
    let chain = Chain::with_access(Some((config, dir.path().join("bearer"))));
    chain.end_at_relay();
    let old = chain.old_child();
    assert_eq!(chain.ask_as(&old, false, None).0, 401);
    assert_eq!(chain.ask_as(&old, false, Some("wrong")).0, 401);
    // Shape history is not granted here.
    assert_eq!(chain.ask_as(&old, true, Some(TOKEN)).0, 403);
    chain.assert_only_the_end(chain.ask_as(&old, false, Some(TOKEN)), chain.head);
    grant.revision = 2;
    grant.revoked = true;
    authority.apply(&grant, "revoke").unwrap();
    assert_eq!(chain.ask_as(&old, false, Some(TOKEN)), (403, vec![]));
}
