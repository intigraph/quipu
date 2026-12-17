use super::{append::serve, grant, request};
use quipu::{Store, writer_scope::WriteOperation};
use serde_json::{Value, json};

const SEED: &str = r#"INSERT DATA { GRAPH <urn:g:a> {
    <urn:record:1> <urn:rev> 7 ;
    <urn:modified> "2026-01-01T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>
} }"#;

fn seed_graph(address: &str) {
    assert_eq!(
        request(
            address,
            "operator",
            "/update",
            SEED,
            "application/sparql-update"
        )
        .0,
        200
    );
}

fn body() -> Value {
    body_for("urn:record:1")
}

fn body_for(parent: &str) -> Value {
    let child = format!("{parent}/entry/1");
    json!({
        "graph":"urn:g:a", "subject":parent, "expected_revision":7,
        "absent_subject":child,
        "additions":[
            {"subject":parent,"predicate":"urn:tag","value":{"string":"yes"}},
            {"subject":child,"predicate":"urn:text","value":{"string":"hello"}}
        ]
    })
}

fn send(address: &str, body: &Value) -> (u16, Value) {
    request(
        address,
        "alice",
        "/cas",
        &body.to_string(),
        "application/json",
    )
}

#[tokio::test]
async fn scoped_cas_stale_revision_is_a_conflict() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/ontology/");
    store.graph_create("urn:g:a").unwrap();
    let mut update = grant(&store, "alice", "urn:g:a");
    update.operations = std::collections::BTreeSet::from([WriteOperation::Update]);
    store.writer_grant_apply(&update).unwrap();
    let config = quipu::config::ServerConfig {
        update_cas: std::collections::BTreeMap::from([(
            "urn:g:a".into(),
            serde_json::from_value(scope()).unwrap(),
        )]),
        ..Default::default()
    };
    let (shared, address, serving) = serve(
        store,
        crate::update::cas::configure(crate::update::routes(), &config),
    )
    .await;
    tokio::task::spawn_blocking(move || {
        seed_graph(&address);
        let before = shared.lock().latest_tx_id().unwrap();
        let mut stale = body();
        stale["expected_revision"] = json!(6);
        let (status, error) = send(&address, &stale);
        assert_eq!(status, 409);
        assert_eq!(error, json!({"error":"conflict"}));
        assert_eq!(shared.lock().latest_tx_id().unwrap(), before);
        assert_eq!(send(&address, &body()).0, 200);
    })
    .await
    .unwrap();
    serving.abort();
}

fn scope() -> Value {
    json!({"subject_prefix":"urn:record:", "predicates":["urn:tag","urn:text"],
        "revision_predicate":"urn:rev", "modified_predicate":"urn:modified"})
}

fn narrow(store: &Store) -> quipu::writer_scope::WriteGrant {
    let mut spec = serde_json::to_value(grant(store, "alice", "urn:g:a")).unwrap();
    spec["operations"] = json!(["cas"]);
    spec["cas_scope"] = scope();
    serde_json::from_value(spec).unwrap()
}

#[test]
fn scoped_cas_grant_is_exclusive_and_metadata_is_reserved() {
    let store = Store::open_in_memory().unwrap();
    store.graph_create("urn:g:a").unwrap();
    let spec = serde_json::to_value(narrow(&store)).unwrap();
    for (key, value) in [
        ("operations", json!(["cas", "update"])),
        ("operations", json!(["comment_append"])),
        ("cas_scope", Value::Null),
        ("cas_scope", {
            let mut s = scope();
            s["predicates"] = json!(["urn:rev"]);
            s
        }),
        ("cas_scope", {
            let mut s = scope();
            s["modified_predicate"] = json!("urn:rev");
            s
        }),
    ] {
        let mut bad = spec.clone();
        bad[key] = value;
        assert!(
            store
                .writer_grant_apply(&serde_json::from_value(bad).unwrap())
                .is_err()
        );
    }
}

#[tokio::test]
async fn scoped_cas_one_winner_no_partial_writes_or_replay() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/ontology/");
    store.graph_create("urn:g:a").unwrap();
    store.graph_create("urn:g:b").unwrap();
    let grant = narrow(&store);
    store.writer_grant_apply(&grant).unwrap();
    let (shared, address, serving) = serve(store, crate::update::routes()).await;
    tokio::task::spawn_blocking(move || exercise_cas(shared, address, grant))
        .await
        .unwrap();
    serving.abort();
}

fn exercise_cas(
    shared: crate::SharedStore,
    address: String,
    mut grant: quipu::writer_scope::WriteGrant,
) {
    seed_graph(&address);
    let before = shared.lock().latest_tx_id().unwrap();
    assert_eq!(send(&address, &body_for("urn:foreign:1")).0, 403);
    for (path, value) in [
        ("/graph", "urn:g:b"),
        ("/subject", "urn:foreign"),
        ("/absent_subject", "urn:record:2/entry/1"),
        ("/additions/1/subject", "urn:record:2"),
        ("/additions/1/predicate", "urn:status"),
        ("/additions/1/predicate", "urn:title"),
        ("/additions/0/predicate", "urn:rev"),
        ("/additions/0/predicate", "urn:modified"),
    ] {
        let mut bad = body();
        *bad.pointer_mut(path).unwrap() = json!(value);
        assert_eq!(send(&address, &bad).0, 403, "{bad}");
    }
    let mut mixed = body();
    mixed["delete"] = json!([]);
    assert_eq!(send(&address, &mixed).0, 422);
    assert_eq!(
        request(
            &address,
            "alice",
            "/update",
            SEED,
            "application/sparql-update"
        )
        .0,
        403
    );
    assert_eq!(shared.lock().latest_tx_id().unwrap(), before);
    let barrier = std::sync::Barrier::new(2);
    let mut results = std::thread::scope(|s| {
        let run = || {
            barrier.wait();
            send(&address, &body())
        };
        let other = s.spawn(run);
        [run(), other.join().unwrap()]
    });
    results.sort_by_key(|r| r.0);
    assert_eq!([results[0].0, results[1].0], [200, 409], "{results:?}");
    let report = &results[0].1;
    assert_eq!(report["revision"], 8);
    let tx = report["tx"].as_i64().unwrap();
    {
        let store = shared.lock();
        assert_eq!(
            store.transaction_auth(tx).unwrap().unwrap().principal,
            "urn:writer:alice"
        );
        let facts = store
            .current_facts_in_graph(store.registered_graph_id("urn:g:a").unwrap().unwrap())
            .unwrap();
        assert_eq!(facts.len(), 4);
        assert!(facts.iter().all(|f| f.tx == tx));
        assert!(facts.iter().any(|f| f.value == quipu::Value::Int(8)));
        assert!(facts.iter().any(|f| matches!(&f.value,quipu::Value::Typed{lexical,..} if lexical==report["modified"].as_str().unwrap())));
    }
    assert_eq!(send(&address, &body()).0, 409);
    let mut occupied = body();
    occupied["expected_revision"] = json!(8);
    assert_eq!(send(&address, &occupied).0, 409);
    grant.revision += 1;
    grant.revoked = true;
    shared.lock().writer_grant_apply(&grant).unwrap();
    assert_eq!(send(&address, &occupied).0, 403);
    assert_eq!(shared.lock().latest_tx_id().unwrap(), tx);
}
