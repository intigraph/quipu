//! Continuous signed tail into a file shared with the local endpoint.
use super::*;
use quipu::local_endpoint::{LocalEndpoint, LocalResponse};
use serde_json::json;
use tokio::sync::Notify;

const PROJECT: &str = "https://seeds.example/project/demo";
const PEOPLE: [(&str, &str); 2] = [("alice", "urn:draft:alice"), ("bob", "urn:draft:bob")];
const N: usize = 60;

// Drop the first response body on demand. The real follower must reopen
// the stream from its persisted cursor without any help from the reader.
#[derive(Default)]
struct Link {
    cut: Notify,
    disconnected: Notify,
    resume: Notify,
    since: std::sync::atomic::AtomicI64,
}

struct Transport(InProcess, Arc<Link>);

impl Upstream for Transport {
    fn open(
        &self,
        request: StreamRequest,
    ) -> BoxFuture<'static, Option<BoxStream<'static, String>>> {
        let link = self.1.clone();
        let since = request.since;
        let stream = self.0.open(request);
        Box::pin(async move {
            if since != 0 {
                link.since.store(since, Ordering::SeqCst);
                link.resume.notified().await;
                return stream.await;
            }
            Some(
                stream
                    .await?
                    .take_until(async move {
                        link.cut.notified().await;
                        link.disconnected.notify_one();
                    })
                    .boxed(),
            )
        })
    }

    fn challenge(&self, session: String, nonce: [u8; 16]) -> BoxFuture<'static, bool> {
        self.0.challenge(session, nonce)
    }
}

fn commit(master: &SharedStore, n: usize) -> (i64, Instant) {
    let mut store = master.lock();
    let now = quipu::time::now_iso();
    let entity = store
        .intern(&format!("https://seeds.example/item/{n}"))
        .unwrap();
    let facts = [
        ("https://schema.org/name", format!("ticketneedle{n}")),
        ("https://seeds.example/status", "open".into()),
        ("https://schema.org/identifier", format!("demo-{n}")),
    ]
    .map(|(p, v)| quipu::Datum {
        entity,
        attribute: store.intern(p).unwrap(),
        value: quipu::Value::Str(v),
        valid_from: now.clone(),
        valid_to: None,
        op: quipu::Op::Assert,
    });
    let graph = store.graph_create(PROJECT).unwrap();
    let tx = store
        .transact_to_graph(&facts, &now, None, None, graph)
        .unwrap();
    let at = Instant::now();
    master.commit_wake.send_replace(());
    (tx, at)
}

fn endpoint(root: &std::path::Path, relay: &Store, master: &SharedStore) -> LocalEndpoint {
    let state = root.join("state");
    std::fs::create_dir(&state).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let source = master.read();
    let mut sets = vec![json!({
        "id":"relay","kind":"relay","members":[PROJECT],"path":root.join("relay.db"),
        "store_id":relay.store_id().unwrap(),"log_epoch":relay.log_epoch().unwrap(),"policy":"p1",
        "upstream_store_id":source.store_id().unwrap(),"upstream_log_epoch":source.log_epoch().unwrap()
    })];
    let mut grants = vec![];
    for (i, (person, graph)) in PEOPLE.into_iter().enumerate() {
        let path = root.join(format!("{person}.db"));
        let mini = Store::create_in_space(path.to_str().unwrap(), 2 + i as i64).unwrap();
        quipu::tool_graph_create(&mini, &json!({"graph":graph})).unwrap();
        sets.push(json!({
            "id":person,"kind":"bound_mini","members":[graph],"path":path,
            "store_id":mini.store_id().unwrap(),"log_epoch":mini.log_epoch().unwrap(),"policy":"p1",
            "references":[PROJECT],"actions":{"urn:Note":"local"}
        }));
        grants.push(json!({"principal":person,"graph":PROJECT,"mode":"read"}));
        grants.push(json!({"principal":person,"graph":graph,"mode":"write"}));
    }
    LocalEndpoint::open(
        serde_json::from_value(json!({
            "generation":1,"state_dir":state,"base_ns":"https://example.org/local/",
            "sets":sets,"grants":grants
        }))
        .unwrap(),
    )
    .unwrap()
}

fn read(
    e: &LocalEndpoint,
    person: &str,
    graph: &str,
    token: &str,
    keyword: bool,
    min: &[&str],
) -> LocalResponse {
    if keyword {
        e.search(
            Some(person),
            &json!({"graph":graph,"mode":"keyword","query":token}),
            min,
        )
    } else {
        e.query(
            Some(person),
            &json!({"query":format!(
                "SELECT ?s FROM <{graph}> WHERE {{ ?s <https://schema.org/name> \"{token}\" }}"
            )}),
            min,
        )
    }
}

fn drafts(e: &LocalEndpoint) {
    for (i, (person, graph)) in PEOPLE.into_iter().enumerate() {
        let other = PEOPLE[1 - i].0;
        let token = format!("{person}private");
        let knot = |g| {
            json!({"graph":g,"timestamp":quipu::time::now_iso(),
            "turtle":format!("<urn:{person}> a <urn:Note> ; <https://schema.org/name> \"{token}\" .")})
        };
        assert_eq!(
            e.knot(Some(person), &knot(PROJECT)).reason(),
            Some("read_only_graph")
        );
        assert_eq!(
            e.knot(Some(other), &knot(graph)).reason(),
            Some("graph_not_authorized")
        );
        let r = e.knot(Some(person), &knot(graph));
        assert_eq!(r.status, 200, "{r:?}");
        for keyword in [false, true] {
            let r = read(e, person, graph, &token, keyword, &[]);
            assert_eq!(r.body["count"], 1, "{r:?}");
            denied(e, other, graph, &token, keyword);
            let r = read(e, person, PROJECT, &token, keyword, &[]);
            assert_eq!(r.body["count"], 0, "{r:?}");
        }
    }
}

fn denied(e: &LocalEndpoint, person: &str, graph: &str, token: &str, keyword: bool) {
    let r = read(e, person, graph, token, keyword, &[]);
    assert_eq!(
        r.reason(),
        Some(if keyword {
            "graph_not_authorized"
        } else {
            "scope_not_contained"
        })
    );
    assert!(r.body.get("rows").is_none() && r.body.get("results").is_none());
}

fn observe_reader(e: &LocalEndpoint, i: usize, n: usize, (tx, at): (i64, Instant)) -> Duration {
    let token = format!("ticketneedle{n}");
    let expected = format!("https://seeds.example/item/{n}");
    loop {
        let keyword = i % 2 == 1;
        let r = read(
            e,
            PEOPLE[i / 2].0,
            PROJECT,
            &token,
            keyword,
            &[&tx.to_string()],
        );
        assert!(
            at.elapsed() < Duration::from_secs(15),
            "gap tx={tx} reader={i} {r:?}"
        );
        if r.reason() == Some("min_source_tx_not_covered")
            || (r.status == 503
                && r.body
                    .to_string()
                    .contains("composition vocabulary is stale"))
        {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        assert_eq!(r.status, 200, "{r:?}");
        assert_eq!(r.header("x-quipu-relay-staleness-ms"), Some("unknown"));
        assert!(
            r.header("x-quipu-replica-source-tx")
                .unwrap()
                .parse::<i64>()
                .unwrap()
                >= tx
        );
        assert_eq!(r.body["count"], 1, "{r:?}");
        if keyword {
            assert_eq!(r.body["results"][0]["graph"], PROJECT);
            assert_eq!(r.body["results"][0]["entity"], expected, "{r:?}");
        } else {
            assert_eq!(r.body["rows"][0]["s"], expected, "{r:?}");
        }
        return at.elapsed();
    }
}

fn observe(e: &LocalEndpoint, n: usize, stamp: (i64, Instant)) -> [Duration; 4] {
    std::array::from_fn(|i| observe_reader(e, i, n, stamp))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn continuous_local_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let (master, key) = source(true);
    let seed = commit(&master, 0);
    let mut store = Store::open(dir.path().join("relay.db").to_str().unwrap()).unwrap();
    crate::base::apply_search(&mut store, &Default::default());
    store.search_config_mut().parallel = false;
    let link = Arc::new(Link::default());
    let opens = Arc::new(AtomicUsize::new(0));
    let upstream = Transport(
        InProcess {
            pause_coverage: Default::default(),
            held: Default::default(),
            master: master.clone(),
            answering: Arc::new(AtomicBool::new(true)),
            opens: opens.clone(),
        },
        link.clone(),
    );
    let relay = Arc::new(
        Relay::new(
            &store,
            vec![PROJECT.into()],
            vec![],
            master.read().store_id().unwrap(),
            &key,
            Arc::new(upstream),
        )
        .unwrap(),
    );
    let mut handle = StoreHandle::writer_only(store);
    handle.relay = Some(relay.clone());
    let shared = Arc::new(handle);
    let task = crate::relay::start(shared.clone(), relay.clone());
    tokio::time::timeout(Duration::from_secs(10), async {
        while relay.freshness().coverage != Some(seed.0) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("signed bootstrap coverage");
    assert!(shared.read().lookup("urn:item:1").unwrap().is_none());
    assert_eq!(
        relay.fresh_proof(Duration::from_secs(10)).await,
        Some(seed.0)
    );
    let e = endpoint(dir.path(), &shared.read(), &master);
    observe(&e, 0, seed);
    drafts(&e);

    // Give each reader its own ordered queue so another reader's retries
    // cannot delay its probes. All four measure from the same commit instant.
    let mut samples: [Vec<Duration>; 4] = Default::default();
    std::thread::scope(|scope| {
        let mut readers = Vec::new();
        let endpoint = &e;
        for (i, series) in samples.iter_mut().enumerate() {
            let (send, recv) = std::sync::mpsc::channel::<(i64, Instant)>();
            readers.push(send);
            scope.spawn(move || {
                for n in 1..=N {
                    let stamp = recv.recv_timeout(Duration::from_secs(10)).unwrap();
                    assert_eq!(stamp.0, seed.0 + n as i64);
                    series.push(observe_reader(endpoint, i, n, stamp));
                }
            });
        }
        for n in 1..=N {
            let stamp = commit(&master, n);
            for reader in &readers {
                reader.send(stamp).unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    for (i, mut series) in samples.into_iter().enumerate() {
        series.sort();
        assert_eq!(series.len(), N);
        let p95 = series[(N * 95).div_ceil(100) - 1];
        eprintln!(
            "{} {} n={N} gaps=0 p95={p95:?} max={:?}",
            PEOPLE[i / 2].0,
            ["query", "keyword"][i % 2],
            series[N - 1]
        );
        assert!(p95 < Duration::from_secs(5));
    }

    link.cut.notify_one();
    tokio::time::timeout(Duration::from_secs(5), link.disconnected.notified())
        .await
        .unwrap();
    let missed = commit(&master, N + 1);
    let token = format!("ticketneedle{}", N + 1);
    for (person, _) in PEOPLE {
        for keyword in [false, true] {
            let r = read(&e, person, PROJECT, &token, keyword, &[]);
            assert_eq!(r.body["count"], 0, "{r:?}");
            assert_eq!(r.header("x-quipu-relay-staleness-ms"), Some("unknown"));
            let r = read(
                &e,
                person,
                PROJECT,
                &token,
                keyword,
                &[&missed.0.to_string()],
            );
            assert_eq!(
                (r.status, r.reason()),
                (409, Some("min_source_tx_not_covered"))
            );
        }
    }
    link.resume.notify_one();
    eprintln!("reconnect {:?}", observe(&e, N + 1, missed));
    assert_eq!(link.since.load(Ordering::SeqCst), missed.0 - 1);
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    observe(&e, N + 2, commit(&master, N + 2));
    assert!(e.revoke_grant("alice", PROJECT));
    for keyword in [false, true] {
        denied(&e, "alice", PROJECT, &token, keyword);
        assert_eq!(
            read(&e, "bob", PROJECT, &token, keyword, &[]).body["count"],
            1
        );
    }
    assert!(e.revoke_binding("alice"));
    for keyword in [false, true] {
        denied(&e, "alice", PEOPLE[0].1, "aliceprivate", keyword);
        assert_eq!(
            read(&e, "bob", PEOPLE[1].1, "bobprivate", keyword, &[]).body["count"],
            1
        );
    }
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}
