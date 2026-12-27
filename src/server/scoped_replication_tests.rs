use super::*;
use axum::{Router, body::Body, http::Request, response::Response};
use quipu::read_authorization::{OwnerReadPolicy, ReadGrant, ReadOperation};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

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

#[tokio::test]
async fn live_grants_cover_bootstrap_tail_context_and_challenge() {
    let _serial = crate::publication::asof::SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let policy = dir.path().join("policy.db");
    let registry = dir.path().join("registry.json");
    let owner = "urn:owner";
    let mut authority = OwnerReadPolicy::open(policy.to_str().unwrap(), owner).unwrap();
    let mut grant = ReadGrant {
        store_wide_shapes: Default::default(),
        version: 1,
        id: "urn:grant".into(),
        principal: "urn:follower".into(),
        graphs: [BOARD.to_string()].into(),
        operations: [ReadOperation::Query].into(),
        valid_from: 1,
        valid_until: quipu::time::epoch_secs() + 3600,
        max_offline_seconds: 60,
        issuer: owner.into(),
        revision: 1,
        revoked: false,
    };
    authority.apply(&grant, "fixture").unwrap();
    let credential = |token: &str| {
        json!({"credential_id":token, "principal":"urn:follower",
        "audience":"quipu","token_sha256":format!("{:x}",Sha256::digest(token.as_bytes()))})
    };
    std::fs::write(
        &registry,
        json!({"version":1,"credentials":[credential("first"),credential("second")]}).to_string(),
    )
    .unwrap();
    let config = quipu::config::ServerConfig {
        auth_token: Some("writer".into()),
        scoped_replication: Some(
            quipu::read_authorization::profile::ScopedReplicationConfig {
                shape_scopes: Default::default(),
                credentials_file: registry.display().to_string(),
                policy: quipu::read_authorization::profile::ScopedReadConfig {
                    policy_path: policy.display().to_string(),
                    owner: owner.into(),
                },
            },
        ),
        ..Default::default()
    };
    let (store, _) = source(true);
    let id = store.read().store_id().unwrap();
    let policy = crate::auth::bearer_policy(&config);
    let make_app = |auth_policy| {
        crate::auth_guard::layer(
            crate::publication::acquisition_routes()
                .route(
                    "/update",
                    axum::routing::post(|| async { "mutation reached" }),
                )
                .with_state(store.clone()),
            crate::auth_guard::Config {
                auth_policy,
                session_keys: Default::default(),
                attest_store: store.clone(),
                replica_config: None,
                read_only: false,
                is_relay: false,
                scoped_enabled: false,
            },
        )
    };
    let app = make_app(policy.clone());
    let bootstrap = "/share/asof";
    let tail = "/replicate/stream";
    let challenge = "/replicate/challenge";
    let cut = json!({"graphs":[BOARD],"expected_store_id":id});
    let mut open = cut.clone();
    open["since"] = json!(0);
    assert_eq!(
        post(&app, "/update", "first", &cut).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(&app, tail, "first", &open).await.status(),
        StatusCode::FORBIDDEN
    );
    grant.operations = [ReadOperation::Replicate].into();
    grant.revision += 1;
    authority.apply(&grant, "fixture").unwrap();
    for (route, body) in [(bootstrap, &cut), (tail, &open)] {
        for field in ["graphs", "context_graphs"] {
            let mut denied = body.clone();
            denied[field] = json!(["urn:unapproved"]);
            assert_eq!(
                post(&app, route, "first", &denied).await.status(),
                StatusCode::FORBIDDEN
            );
        }
    }
    // A fact grant alone does not disclose global history.
    let shapes = || {
        Request::post(tail)
            .header("Authorization", "Bearer first")
            .header("Content-Type", "application/json")
            .header("X-Quipu-Shapes", "v1")
            .body(Body::from(open.to_string()))
            .unwrap()
    };
    assert_eq!(
        app.clone().oneshot(shapes()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let enabled = policy.with_scoped_shapes();
    assert_eq!(
        make_app(enabled.clone())
            .oneshot(shapes())
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let bound_registry = enabled.scoped_replication().unwrap().1.clone();
    let rebound = enabled
        .with_scoped_replication(config.scoped_replication.clone().unwrap(), bound_registry)
        .unwrap();
    assert!(!rebound.allows_scoped_shapes());
    let response = post(&app, bootstrap, "first", &cut).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(std::str::from_utf8(&bytes).unwrap().contains("urn:item:1"));
    let pending_cut = post(&app, bootstrap, "first", &cut).await;
    assert_eq!(pending_cut.status(), StatusCode::OK);
    let response = post(&app, tail, "first", &open).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut events = Events {
        bytes: response.into_body().into_data_stream(),
        buffer: String::new(),
    };
    let (_, data) = events.next(Duration::from_secs(5)).await.unwrap();
    let session = serde_json::from_str::<Json>(&data).unwrap()["session"].clone();
    let nonce = json!({"session":session,"nonce":"11".repeat(16)});
    for token in ["second", "writer"] {
        assert_eq!(
            post(&app, challenge, token, &nonce).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        post(&app, challenge, "first", &nonce).await.status(),
        StatusCode::ACCEPTED
    );
    grant.revoked = true;
    grant.revision += 1;
    authority.apply(&grant, "revocation").unwrap();
    assert!(
        axum::body::to_bytes(pending_cut.into_body(), 1 << 20)
            .await
            .unwrap()
            .is_empty()
    );
    for (route, body) in [(bootstrap, &cut), (tail, &open)] {
        assert_eq!(
            post(&app, route, "first", body).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    {
        assert!(matches!(
            post(&app, challenge, "first", &nonce).await.status(),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ));
    }
    assert!(
        tokio::time::timeout(Duration::from_secs(5), events.bytes.next())
            .await
            .unwrap()
            .is_none()
    );
    grant.revoked = false;
    grant.revision += 1;
    authority.apply(&grant, "restore").unwrap();
    std::fs::remove_file(registry).unwrap();
    assert_eq!(
        post(&app, tail, "first", &open).await.status(),
        StatusCode::FORBIDDEN
    );
}
