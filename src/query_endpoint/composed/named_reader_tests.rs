use super::*;

fn reader_registry() -> String {
    let mut file: JsonValue = serde_json::from_str(&registry()).unwrap();
    file["credentials"][0]["read_only"] = json!(true);
    file["credentials"].as_array_mut().unwrap().push(json!({
        "credential_id":"writer", "principal":"urn:writer", "audience":"quipu",
        "token_sha256": format!("{:x}", Sha256::digest(b"test-writer"))
    }));
    file.to_string()
}

#[tokio::test]
async fn named_reader_split_and_legacy_results_match_until_revoked() {
    let f = fx(false);
    std::fs::write(&f.registry, reader_registry()).unwrap();
    let expected = read(guarded_query(f.legacy.clone(), &f.registry)).await;
    assert_eq!(expected.0, StatusCode::OK);
    assert!(String::from_utf8_lossy(&expected.1).contains("answer"));
    let split = guarded_query(f.state, &f.registry);
    assert_eq!(read(split.clone()).await, expected);
    std::fs::write(&f.registry, r#"{"version":1,"credentials":[]}"#).unwrap();
    assert_eq!(read(split).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        read(guarded_query(f.legacy, &f.registry)).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn named_reader_revoked_during_query_cannot_receive_buffered_results() {
    let f = fx(true);
    std::fs::write(&f.registry, reader_registry()).unwrap();
    let result = send(
        f.state,
        json!({"query":"ASK { GRAPH <urn:app> {?s ?p ?o} }"}),
        "",
        None,
        Some("test-reader"),
    )
    .await;
    assert_eq!(result.0, StatusCode::FORBIDDEN);
    assert!(std::fs::read_to_string(f.registry).unwrap().contains("[]"));
}

#[test]
fn named_reader_denied_on_all_write_routes() {
    use quipu::http_auth::{AccessDecision, WRITE_ENDPOINTS, authorize_http_bearers};
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), reader_registry()).unwrap();
    for auth_token in [None, Some("writer".to_owned())] {
        let policy = crate::auth::bearer_policy(&quipu::config::ServerConfig {
            auth_token,
            crew_credentials_file: Some(file.path().to_string_lossy().into_owned()),
            ..Default::default()
        });
        let header = Some("Bearer test-reader");
        assert!(policy.named_principal(header).is_some());
        for token in ["test-writer", "writer"] {
            let header = format!("Bearer {token}");
            assert_eq!(
                authorize_http_bearers("/update", "POST", false, &policy, Some(&header), 1)
                    .decision,
                AccessDecision::Allow
            );
        }
        for path in WRITE_ENDPOINTS.iter().copied().chain(["/rdf-graph-store"]) {
            for method in ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
                if quipu::http_auth::is_write_request(path, method) {
                    let auth = authorize_http_bearers(path, method, false, &policy, header, 1);
                    assert_eq!(
                        auth.decision,
                        AccessDecision::Unauthorized,
                        "{method} {path}"
                    );
                    assert_eq!(auth.generation, None);
                }
            }
        }
    }
}

fn guarded_query(state: SharedStore, registry: &std::path::Path) -> Router {
    let policy = crate::auth::bearer_policy(&quipu::config::ServerConfig {
        auth_token: Some("test-shared".into()),
        crew_credentials_file: Some(registry.to_string_lossy().into_owned()),
        read_auth: quipu::http_auth::ReadAuth::Bearer,
        ..Default::default()
    });
    crate::auth_guard::layer(
        Router::new()
            .route("/query", post(crate::query_endpoint::query_post_http))
            .with_state(state.clone()),
        crate::auth_guard::Config {
            auth_policy: policy,
            session_keys: Default::default(),
            attest_store: state,
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    )
}

async fn read(app: Router) -> (StatusCode, Vec<u8>) {
    let query = json!({"query":"SELECT ?o FROM <urn:app> WHERE { <urn:s> <urn:p> ?o }"});
    let response = app
        .oneshot(
            Request::post("/query")
                .header("authorization", "Bearer test-reader")
                .header("content-type", "application/json")
                .body(Body::from(query.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    (
        response.status(),
        to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec(),
    )
}

#[test]
fn legacy_named_reader_without_restriction_retains_write_access() {
    use quipu::http_auth::{AccessDecision, AuthGeneration, authorize_http_bearers};
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), registry()).unwrap();
    let policy = crate::auth::bearer_policy(&quipu::config::ServerConfig {
        auth_token: Some("writer".into()),
        crew_credentials_file: Some(file.path().to_string_lossy().into_owned()),
        ..Default::default()
    });
    let auth = authorize_http_bearers(
        "/update",
        "POST",
        false,
        &policy,
        Some("Bearer test-reader"),
        1,
    );
    assert_eq!(auth.decision, AccessDecision::Allow);
    assert_eq!(auth.generation, Some(AuthGeneration::Named));
}

#[test]
fn named_reader_restriction_is_strict_and_registry_specific() {
    use quipu::crew_credentials::CredentialRegistry;
    let bytes = reader_registry();
    assert!(CredentialRegistry::parse(bytes.as_bytes(), "quipu").is_err());
    assert!(CredentialRegistry::parse_scoped(bytes.as_bytes(), "quipu").is_err());
    for invalid in [json!(null), json!("true"), json!(1)] {
        let mut file: JsonValue = serde_json::from_str(&bytes).unwrap();
        file["credentials"][0]["read_only"] = invalid;
        assert!(CredentialRegistry::parse_named(file.to_string().as_bytes(), "quipu").is_err());
    }
}
