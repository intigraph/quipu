use super::*;
use axum::{body::BodyDataStream, response::Response};
use futures::StreamExt;
use quipu::read_authorization::{OwnerReadPolicy, ReadGrant, ReadOperation};
use ring::signature::Ed25519KeyPair;
use serde_json::Value;

pub(super) const STREAM: &str = "/replicate/stream";
const CHALLENGE: &str = "/replicate/challenge";

pub(super) fn setup() -> (Fx, Router, Value) {
    let f = fx(false);
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    f.state
        .writer
        .lock()
        .set_signing_identity(Arc::new(quipu::signing::SigningIdentity::new(
            Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
            "quipu",
        )));
    let app = crate::publication::acquisition_routes().with_state(f.state.clone());
    let serving = f.state.central_reads.get().unwrap();
    let plan = serving.dataset.catalog().plan_read(&[GRAPH]).unwrap();
    let route = plan[0].owner;
    let body = json!({"graphs":[GRAPH],"owner_cursor":{"store_id":route.store_id,"log_epoch":route.log_epoch,"local_tx":0}});
    (f, app, body)
}

pub(super) async fn send_request(app: &Router, path: &str, body: &Value) -> Response {
    app.clone()
        .oneshot(
            Request::post(path)
                .header("authorization", "Bearer test-reader")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn next(stream: &mut BodyDataStream) -> Option<Value> {
    let bytes = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("stream stalled")?
        .unwrap();
    let data = std::str::from_utf8(&bytes)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    Some(serde_json::from_str(data).unwrap())
}

async fn open(app: &Router, body: &Value) -> (BodyDataStream, Value) {
    let response = send_request(app, STREAM, body).await;
    if response.status() != 200 {
        let status = response.status();
        let message = to_bytes(response.into_body(), 4096).await.unwrap();
        panic!(
            "open {body} returned {status}: {}",
            String::from_utf8_lossy(&message)
        );
    }
    let mut stream = response.into_body().into_data_stream();
    let frame = next(&mut stream).await.unwrap();
    assert_eq!(
        frame["source"]["store_id"],
        body["owner_cursor"]["store_id"]
    );
    assert_eq!(
        frame["source"]["log_epoch"],
        body["owner_cursor"]["log_epoch"]
    );
    assert_eq!(frame["since"], body["owner_cursor"]["local_tx"]);
    (stream, frame)
}

#[tokio::test]
async fn owner_stream_resume_isolated_and_wakes_without_legacy_commit() {
    let (f, app, mut body) = setup();
    let (mut stream, _) = open(&app, &body).await;
    let first = next(&mut stream).await.unwrap();
    assert!(first["source_tx"].is_number(), "{first}");
    drop(stream);
    body["owner_cursor"]["local_tx"] = first["source_tx"].clone();
    let (mut stream, session) = open(&app, &body).await;
    let second = next(&mut stream).await.unwrap();
    assert!(second["source_tx"].as_i64().unwrap() > first["source_tx"].as_i64().unwrap());
    assert!(!second.to_string().contains("Lab item"));
    let head = next(&mut stream).await.unwrap();
    assert!(head["watermark"].as_i64().unwrap() > second["source_tx"].as_i64().unwrap());
    f.router
        .owner(GRAPH)
        .unwrap()
        .update(&BTreeSet::from([GRAPH.to_owned()]), |store| {
            let g = store.committed_graph_id(GRAPH)?.unwrap();
            quipu::rdf::ingest_rdf_to_graph(
                store,
                &b"<urn:new> <urn:title> \"wake\" ."[..],
                oxrdfio::RdfFormat::NTriples,
                None,
                "2026-01-02T00:00:00Z",
                None,
                None,
                g,
            )?;
            Ok(())
        })
        .unwrap();
    let tx = next(&mut stream).await.unwrap();
    assert!(tx.to_string().contains("wake"), "{tx}");
    assert_eq!(
        next(&mut stream).await.unwrap()["watermark"],
        tx["source_tx"]
    );
    let challenge = json!({"session":session["session"],"nonce":"aa".repeat(16)});
    assert_eq!(
        send_request(&app, CHALLENGE, &challenge).await.status(),
        202
    );
    let proof = next(&mut stream).await.unwrap();
    assert_eq!(proof["nonce"], challenge["nonce"]);
    assert_eq!(proof["watermark"], tx["source_tx"]);
}

#[tokio::test]
async fn owner_stream_refuses_ambiguous_and_invalid_cursors() {
    let (_f, app, body) = setup();
    for (key, value) in [
        ("store_id", json!("wrong")),
        ("log_epoch", json!("old")),
        ("local_tx", json!(-1)),
        ("local_tx", json!(9999)),
    ] {
        let mut bad = body.clone();
        bad["owner_cursor"][key] = value;
        assert_eq!(send_request(&app, STREAM, &bad).await.status(), 400);
    }
    for graph in ["urn:other", quipu::schema::ROOT_GRAPH_IRI] {
        let mut mixed = body.clone();
        mixed["context_graphs"] = json!([graph]);
        assert_eq!(send_request(&app, STREAM, &mixed).await.status(), 400);
    }
    let mut bad = body.clone();
    bad["since"] = json!(0);
    assert_eq!(send_request(&app, STREAM, &bad).await.status(), 422);
    let refused = send_request(&app, STREAM, &json!({"graphs":[GRAPH],"owner_cursor":null})).await;
    assert_eq!(refused.status(), 400);
    assert!(
        String::from_utf8(to_bytes(refused.into_body(), 4096).await.unwrap().to_vec())
            .unwrap()
            .contains("first copy")
    );
}

#[tokio::test]
async fn owner_stream_ends_on_restore_or_reassignment_even_with_buffered_frames() {
    for (file, sql) in [
        (
            "application.db",
            "UPDATE log_epoch SET epoch='restored' WHERE id=1",
        ),
        (
            "legacy.db",
            "UPDATE routed_graph_fence SET generation=2 WHERE iri='urn:app'",
        ),
    ] {
        let (f, app, body) = setup();
        let (mut stream, session) = open(&app, &body).await;
        let db = rusqlite::Connection::open(f._dir.path().join(file)).unwrap();
        assert_eq!(db.execute(sql, []).unwrap(), 1);
        let challenge = json!({"session":session["session"],"nonce":"bb".repeat(16)});
        // The producer may already have detected the change and unregistered.
        assert!(matches!(
            send_request(&app, CHALLENGE, &challenge)
                .await
                .status()
                .as_u16(),
            409 | 404
        ));
        assert!(next(&mut stream).await.is_none());
        assert!(
            !send_request(&app, STREAM, &body)
                .await
                .status()
                .is_success()
        );
    }
}

/// The routes behind the scoped-replication guard, with one grant for `GRAPH`.
pub(super) fn scoped(f: &Fx) -> (Router, OwnerReadPolicy, ReadGrant) {
    let path = f._dir.path().join("policy.db");
    let owner = "urn:authority";
    let mut authority = OwnerReadPolicy::open(path.to_str().unwrap(), owner).unwrap();
    let grant = ReadGrant {
        store_wide_shapes: Default::default(),
        version: 1,
        id: "urn:grant".into(),
        principal: "urn:reader".into(),
        graphs: [GRAPH.to_owned()].into(),
        operations: [ReadOperation::Replicate].into(),
        valid_from: 1,
        valid_until: quipu::time::epoch_secs() + 3600,
        max_offline_seconds: 60,
        issuer: owner.into(),
        revision: 1,
        revoked: false,
    };
    authority.apply(&grant, "fixture").unwrap();
    let config = quipu::config::ServerConfig {
        auth_token: Some("writer".into()),
        scoped_replication: Some(
            quipu::read_authorization::profile::ScopedReplicationConfig {
                shape_scopes: Default::default(),
                credentials_file: f.registry.display().to_string(),
                policy: quipu::read_authorization::profile::ScopedReadConfig {
                    policy_path: path.display().to_string(),
                    owner: owner.into(),
                },
            },
        ),
        ..Default::default()
    };
    let app = crate::auth_guard::layer(
        crate::publication::acquisition_routes().with_state(f.state.clone()),
        crate::auth_guard::Config {
            auth_policy: crate::auth::bearer_policy(&config),
            session_keys: Default::default(),
            attest_store: f.state.clone(),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    );
    (app, authority, grant)
}

#[tokio::test]
async fn owner_stream_grant_never_opens_sibling_and_revocation_ends_delivery() {
    let (f, _, body) = setup();
    let (app, mut authority, mut grant) = scoped(&f);
    for field in ["graphs", "context_graphs"] {
        let mut bad = body.clone();
        bad[field] = json!([ITEMS]);
        assert_eq!(send_request(&app, STREAM, &bad).await.status(), 403);
    }
    let (mut stream, session) = open(&app, &body).await;
    grant.revision += 1;
    grant.revoked = true;
    authority.apply(&grant, "fixture").unwrap();
    let challenge = json!({"session":session["session"],"nonce":"cc".repeat(16)});
    assert!(matches!(
        send_request(&app, CHALLENGE, &challenge)
            .await
            .status()
            .as_u16(),
        403 | 404
    ));
    assert!(next(&mut stream).await.is_none());
}
