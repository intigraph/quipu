//! Open reads through the production auth middleware with an optional bearer.
use super::*;
use axum::{body::Body, http::Request};
use quipu::request_usage::{AuthOutcome, AuthenticatedAttribution};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

fn app() -> axum::Router {
    let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"credentials":[{
        "credential_id":"alice-1", "principal":"urn:crew:alice",
        "audience":"quipu", "token_sha256":format!("{:x}", Sha256::digest(b"alice-fixture"))
    }]}))
    .unwrap();
    let registry = quipu::crew_credentials::CredentialRegistry::parse(&bytes, "quipu").unwrap();
    let policy = quipu::http_auth::BearerPolicy::new(Some("writer-fixture".into()), None, None, 1)
        .unwrap()
        .with_named(registry);
    let routes = ["/ask", "/query", "/search", "/context"]
        .into_iter()
        .fold(axum::Router::new(), |router, path| {
            router.route(path, axum::routing::post(|| async { "open read reached" }))
        });
    layer(
        routes,
        Config {
            auth_policy: policy,
            session_keys: Default::default(),
            attest_store: std::sync::Arc::new(crate::StoreHandle::writer_only(
                quipu::Store::open_in_memory().unwrap(),
            )),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    )
}

async fn call(path: &str, authorization: Option<&str>) -> axum::response::Response {
    let mut request = Request::post(path).header("x-quipu-agent", "agent-adhoc");
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    app()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn outcome(response: &axum::response::Response) -> Option<AuthOutcome> {
    response.extensions().get::<AuthOutcome>().copied()
}

#[tokio::test]
async fn named_bearer_on_open_reads_records_its_principal() {
    for path in ["/ask", "/query", "/search", "/context"] {
        let response = call(path, Some("Bearer alice-fixture")).await;
        assert_eq!(response.status(), 200, "{path}");
        assert_eq!(outcome(&response), Some(AuthOutcome::AuthenticatedNamed));
        assert_eq!(
            response.extensions().get::<AuthenticatedAttribution>(),
            Some(&AuthenticatedAttribution {
                principal: "urn:crew:alice".into(),
                credential_id: Some("alice-1".into()),
            }),
            "{path}"
        );
    }
}

#[tokio::test]
async fn shared_bearer_on_an_open_read_is_authenticated_current() {
    let response = call("/ask", Some("Bearer writer-fixture")).await;
    assert_eq!(response.status(), 200);
    assert_eq!(outcome(&response), Some(AuthOutcome::AuthenticatedCurrent));
    assert_eq!(
        response
            .extensions()
            .get::<AuthenticatedAttribution>()
            .map(|a| a.principal.as_str()),
        Some("legacy-shared-bearer")
    );
}

#[tokio::test]
async fn invalid_bearer_is_recorded_and_still_served() {
    for value in ["Bearer not-a-credential", "Basic YWxpY2U6eA=="] {
        let response = call("/ask", Some(value)).await;
        assert_eq!(response.status(), 200, "served per open-read policy");
        assert_eq!(outcome(&response), Some(AuthOutcome::Invalid));
        assert!(
            response
                .extensions()
                .get::<AuthenticatedAttribution>()
                .is_none()
        );
    }
}

#[tokio::test]
async fn no_bearer_stays_not_required_and_unattributed() {
    let response = call("/ask", None).await;
    assert_eq!(response.status(), 200);
    assert_eq!(outcome(&response), Some(AuthOutcome::NotRequired));
    assert!(
        response
            .extensions()
            .get::<AuthenticatedAttribution>()
            .is_none()
    );
}

/// The bearer refusal must describe signed requests the way the verifier treats
/// them: accepted on reads, and on exactly the attested write routes.
#[tokio::test]
async fn bearer_refusal_names_the_accepted_signed_methods() {
    let response = call("/set", None).await;
    assert_eq!(response.status(), 401);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["reason"], "missing_or_invalid_bearer_token");
    let text = body["provisioning"].as_str().unwrap();
    let writes = quipu::verified_write::ATTESTED_PATHS.join(", ");
    assert!(
        text.contains(&format!(
            "Signed authentication is accepted on read endpoints and, for writes, only on {writes}."
        )),
        "{text}"
    );
    assert!(!text.contains("signed-write routes"), "{text}");
    assert!(
        text.contains("registered, unexpired identity with write scope"),
        "{text}"
    );
}

#[tokio::test]
async fn bearer_refusal_keeps_credentials_private() {
    let response = call("/set", Some("Bearer rejected-fixture")).await;
    assert_eq!(response.status(), 401);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = std::str::from_utf8(&bytes).unwrap();
    for secret in ["rejected-fixture", "writer-fixture", "alice-fixture"] {
        assert!(!body.contains(secret));
    }
}
