//! Legacy and scoped replication registries side by side: each principal
//! authenticates against exactly one registry and keeps that registry's rules.
use super::*;
use axum::{Router, body::Body, http::Request, response::Response};
use quipu::read_authorization::{OwnerReadPolicy, ReadGrant, ReadOperation};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const OTHER: &str = "urn:graph:other";

async fn post(app: &Router, path: &str, token: &str, body: &Json) -> Response {
    app.clone()
        .oneshot(
            Request::post(path)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

fn registry(path: &std::path::Path, entries: &[(&str, &str)]) {
    let credentials: Vec<Json> = entries
        .iter()
        .map(|(token, principal)| {
            json!({"credential_id": token, "principal": principal, "audience": "quipu",
                "token_sha256": format!("{:x}", Sha256::digest(token.as_bytes()))})
        })
        .collect();
    std::fs::write(
        path,
        json!({"version":1,"credentials":credentials}).to_string(),
    )
    .unwrap();
}

/// A signing source with one item in BOARD and one in OTHER.
fn two_graph_source() -> SharedStore {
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
    let g = store.graph_create(OTHER).unwrap();
    store.transact_to_graph(&[datum], T, None, None, g).unwrap();
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let identity = quipu::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    );
    store.set_signing_identity(Arc::new(identity));
    Arc::new(StoreHandle::writer_only(store))
}

#[tokio::test]
async fn disjoint_registries_keep_each_principal_to_its_own_semantics() {
    let _serial = crate::publication::asof::SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let policy = dir.path().join("policy.db");
    let legacy = dir.path().join("legacy.json");
    let scoped = dir.path().join("scoped.json");
    let owner = "urn:owner";
    let mut authority = OwnerReadPolicy::open(policy.to_str().unwrap(), owner).unwrap();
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
        issuer: owner.into(),
        revision: 1,
        revoked: false,
    };
    authority.apply(&grant, "fixture").unwrap();
    registry(&legacy, &[("legacy", "urn:standby")]);
    registry(&scoped, &[("scoped", "urn:relay")]);
    let config = quipu::config::ServerConfig {
        auth_token: Some("writer".into()),
        replication_credentials_file: Some(legacy.display().to_string()),
        scoped_replication: Some(
            quipu::read_authorization::profile::ScopedReplicationConfig {
                shape_scopes: Default::default(),
                credentials_file: scoped.display().to_string(),
                policy: quipu::read_authorization::profile::ScopedReadConfig {
                    policy_path: policy.display().to_string(),
                    owner: owner.into(),
                },
            },
        ),
        ..Default::default()
    };
    let store = two_graph_source();
    let id = store.read().store_id().unwrap();
    let app = crate::auth_guard::layer(
        crate::publication::acquisition_routes()
            .route(
                "/update",
                axum::routing::post(|| async { "mutation reached" }),
            )
            .with_state(store.clone()),
        crate::auth_guard::Config {
            auth_policy: crate::auth::bearer_policy(&config),
            session_keys: Default::default(),
            attest_store: store.clone(),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    );
    let cut = |graph: &str| json!({"graphs":[graph],"expected_store_id":id});
    let open = |graph: &str| {
        let mut body = cut(graph);
        body["since"] = json!(0);
        body
    };
    let (bootstrap, tail, challenge) = ("/share/asof", "/replicate/stream", "/replicate/challenge");

    // The scoped principal gets only its granted slice, and never a write.
    for (route, body) in [(bootstrap, cut(BOARD)), (tail, open(BOARD))] {
        let response = post(&app, route, "scoped", &body).await;
        assert_eq!(response.status(), StatusCode::OK, "scoped {route} in slice");
    }
    for (route, body) in [(bootstrap, cut(OTHER)), (tail, open(OTHER))] {
        let response = post(&app, route, "scoped", &body).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "scoped {route} outside"
        );
    }
    for token in ["scoped", "legacy"] {
        let response = post(&app, "/update", token, &cut(BOARD)).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{token} write");
    }

    // The legacy principal holds no grant and keeps unscoped replication.
    for graph in [BOARD, OTHER] {
        let response = post(&app, bootstrap, "legacy", &cut(graph)).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "legacy bootstrap {graph}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let item = if graph == BOARD {
            "urn:item:1"
        } else {
            "urn:item:other"
        };
        assert!(std::str::from_utf8(&bytes).unwrap().contains(item));
    }

    // A legacy bearer cannot act inside a scoped session, nor the reverse.
    let scoped_session = post(&app, tail, "scoped", &open(BOARD)).await;
    assert_eq!(scoped_session.status(), StatusCode::OK);
    let mut events = Events {
        bytes: scoped_session.into_body().into_data_stream(),
        buffer: String::new(),
    };
    let (_, data) = events.next(Duration::from_secs(5)).await.unwrap();
    let session = serde_json::from_str::<Json>(&data).unwrap()["session"].clone();
    let nonce = json!({"session":session,"nonce":"11".repeat(16)});
    assert_eq!(
        post(&app, challenge, "legacy", &nonce).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(&app, challenge, "scoped", &nonce).await.status(),
        StatusCode::ACCEPTED
    );
    let legacy_session = post(&app, tail, "legacy", &open(OTHER)).await;
    assert_eq!(legacy_session.status(), StatusCode::OK);
    let mut events = Events {
        bytes: legacy_session.into_body().into_data_stream(),
        buffer: String::new(),
    };
    let (_, data) = events.next(Duration::from_secs(5)).await.unwrap();
    let session = serde_json::from_str::<Json>(&data).unwrap()["session"].clone();
    let nonce = json!({"session":session,"nonce":"22".repeat(16)});
    assert_eq!(
        post(&app, challenge, "scoped", &nonce).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(&app, challenge, "legacy", &nonce).await.status(),
        StatusCode::ACCEPTED
    );
}
