use super::*;
use axum::{http::StatusCode, response::IntoResponse};
use tower::ServiceExt;

#[tokio::test]
async fn real_unknown_graph_refuses_before_write_and_names_remedy() {
    let state = std::sync::Arc::new(crate::StoreHandle::writer_only(
        quipu::Store::open_in_memory().unwrap(),
    ));
    let app = crate::snapshot_upload::routes()
        .with_state(state.clone())
        .layer(axum::middleware::from_fn(
            crate::request_middleware::log_request,
        ));
    let input = json!({"graph":"urn:example:catalogue:host", "turtle":
        "<urn:example:job> <http://www.w3.org/2000/01/rdf-schema#label> \"job\" ."});
    let response = app
        .oneshot(
            axum::http::Request::post("/knot")
                .header("content-type", "application/json")
                .body(Body::from(input.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = decoded(response).await;
    assert_eq!(body["reason_code"], "unknown_graph");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("quipu_graph_create")
    );
    assert!(state.lock().lookup("urn:example:job").unwrap().is_none());
    assert!(
        state
            .lock()
            .lookup("urn:example:catalogue:host")
            .unwrap()
            .is_none()
    );
}

async fn decoded(response: Response) -> Value {
    serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 70_000)
            .await
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn every_client_status_has_matching_bounded_body_and_log_reason() {
    for status in 400..500 {
        let response = StatusCode::from_u16(status).unwrap().into_response();
        let (response, log) = prepare("/knot", response, 50199).await;
        assert_eq!(response.status().as_u16(), status);
        let body = decoded(response).await;
        let log = log.unwrap();
        assert_eq!(body["reason_code"], log["reason_code"]);
        assert_eq!(body["request_id"], 50199);
        assert!(body["reason_code"].as_str().unwrap().len() <= 32);
        assert_eq!(log.as_object().unwrap().len(), 5);
    }
}

#[tokio::test]
async fn typed_validation_refusal_preserves_detail_but_never_logs_it() {
    let secret = "private Turtle value and bearer canary";
    let response = crate::base::AppError::from(quipu::Error::ValidationFailed {
        violations: 1,
        messages: vec![secret.into()],
    })
    .into_response();
    let (response, log) = prepare("/knot", response, 50199).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = decoded(response).await;
    assert_eq!(body["reason_code"], "validation_failed");
    assert_eq!(body["violations"][0], secret);
    assert!(!log.unwrap().to_string().contains(secret));
}

#[tokio::test]
async fn rejects_json_before_handler_and_covers_auth_and_method_refusals() {
    async fn handler(axum::Json(_): axum::Json<Value>) -> &'static str {
        panic!("malformed input must never reach handler")
    }
    let app = axum::Router::new()
        .route("/knot", axum::routing::post(handler))
        .layer(axum::middleware::from_fn(
            crate::request_middleware::log_request,
        ));
    for (method, content_type, payload, status) in [
        ("POST", "application/json", "{", 400),
        ("POST", "text/plain", "{}", 415),
        ("GET", "application/json", "{}", 405),
    ] {
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(method)
                    .uri("/knot")
                    .header("content-type", content_type)
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
        assert!(decoded(response).await["reason_code"].is_string());
    }
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        let (response, log) = prepare("/knot", status.into_response(), 4).await;
        assert_eq!(response.status(), status);
        assert_eq!(
            decoded(response).await["reason_code"],
            log.unwrap()["reason_code"]
        );
    }
}

#[tokio::test]
async fn bounds_body_preserves_retry_and_does_not_rewrite_other_routes_or_success() {
    let response = (
        StatusCode::TOO_MANY_REQUESTS,
        [("retry-after", "7")],
        axum::Json(json!({"code":"read_not_started", "reason":"busy", "error":"busy"})),
    )
        .into_response();
    let (response, _) = prepare("/knot", response, 8).await;
    assert_eq!(response.headers()["retry-after"], "7");
    let body = decoded(response).await;
    assert_eq!(body["code"], "read_not_started");
    assert_eq!(body["reason"], "busy");
    let response = (StatusCode::BAD_REQUEST, "x".repeat(70_000)).into_response();
    let (response, log) = prepare("/knot", response, 9).await;
    assert_eq!(decoded(response).await["diagnostic_truncated"], true);
    assert!(log.unwrap().to_string().len() < 200);
    for (path, status) in [
        ("/query", StatusCode::BAD_REQUEST),
        ("/knot", StatusCode::OK),
    ] {
        let (response, log) = prepare(path, (status, "unchanged").into_response(), 10).await;
        assert!(log.is_none());
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap(),
            "unchanged"
        );
    }
}
