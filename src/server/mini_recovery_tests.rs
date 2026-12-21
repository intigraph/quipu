use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

fn fixture(read_only: bool) -> (tempfile::TempDir, crate::SharedStore, Router) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("home.db");
    drop(quipu::Store::open(path.to_str().unwrap()).unwrap());
    drop(quipu::Store::adopt(path.to_str().unwrap()).unwrap());
    let state = Arc::new(crate::StoreHandle::writer_only(
        quipu::Store::open(path.to_str().unwrap()).unwrap(),
    ));
    let app = crate::auth_guard::layer(
        super::routes(),
        crate::auth_guard::Config {
            auth_policy: quipu::http_auth::BearerPolicy::new(
                Some("fixture-only".into()),
                None,
                None,
                1,
            )
            .unwrap(),
            session_keys: Default::default(),
            attest_store: state.clone(),
            replica_config: None,
            read_only,
            is_relay: false,
            scoped_enabled: false,
        },
    )
    .with_state(state.clone());
    (dir, state, app)
}

async fn call(app: Router, path: &str, input: Value, authenticated: bool) -> (u16, Value) {
    let mut request = Request::post(path).header("content-type", "application/json");
    if authenticated {
        request = request.header("authorization", "Bearer fixture-only");
    }
    let response = app
        .oneshot(request.body(Body::from(input.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn mini_recovery_http_requires_authentication_and_exact_scope() {
    let (_dir, state, app) = fixture(false);
    let input = {
        let home = state.read();
        json!({"owner":home.store_id().unwrap(), "log_epoch":home.log_epoch().unwrap()})
    };
    for route in ["/mini/list", "/mini/recover", "/mini/hold", "/mini/promote"] {
        let mut body = input.clone();
        if route != "/mini/list" {
            body["name"] = json!("absent");
        }
        assert_eq!(call(app.clone(), route, body, false).await.0, 401);
    }
    let (status, result) = call(app.clone(), "/mini/list", input.clone(), true).await;
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["schema"], "quipu-mini-list/v1");
    assert_eq!(result["total"], 0);
    assert_eq!(result["complete"], true);
    let mut wrong = input;
    wrong["owner"] = json!("other-owner");
    assert_ne!(call(app, "/mini/list", wrong, true).await.0, 200);
}

#[tokio::test]
async fn mini_recovery_http_read_only_keeps_listing_and_refuses_leases() {
    let (_dir, state, app) = fixture(true);
    let input = {
        let home = state.read();
        json!({"owner":home.store_id().unwrap(), "log_epoch":home.log_epoch().unwrap()})
    };
    assert_eq!(
        call(app.clone(), "/mini/list", input.clone(), true).await.0,
        200
    );
    assert_eq!(
        call(app.clone(), "/mini/promote", json!({}), true).await.0,
        403
    );
    let mut body = input;
    body["name"] = json!("absent");
    assert_eq!(call(app, "/mini/recover", body, true).await.0, 403);
}
