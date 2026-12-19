//! Startup validation and diagnostics for write authentication.

#[path = "write_attest.rs"]
pub(super) mod write_attest;

tokio::task_local! {
    static REQUEST_IDENTITY: Option<quipu::transaction_auth::Identity>;
}

/// Run `work` with `identity` as the request's authenticated evidence.
pub(super) async fn run_identified<F: std::future::Future>(
    identity: Option<quipu::transaction_auth::Identity>,
    work: F,
) -> F::Output {
    REQUEST_IDENTITY.scope(identity, work).await
}

pub(super) fn request_identity() -> Option<quipu::transaction_auth::Identity> {
    REQUEST_IDENTITY.try_with(Clone::clone).ok().flatten()
}

/// Validate the strict session policy before constructing the request router.
pub(super) fn session_key_policy(
    config: &quipu::config::ServerConfig,
) -> quipu::http_auth::SessionKeyPolicy {
    let policy = config.session_keys.clone();
    if let Err(reason) = policy.validate() {
        eprintln!("invalid session key policy: {reason}");
        std::process::exit(2);
    }
    policy
}

/// Keep the read-only write refusal ahead of strict-key authentication.
pub(super) fn session_key_refusal(
    policy: &quipu::http_auth::SessionKeyPolicy,
    req: &axum::extract::Request,
    read_only_write: bool,
) -> Option<axum::response::Response> {
    use axum::response::IntoResponse;
    if read_only_write || policy.allows_unsigned(req.uri().path(), req.method().as_str()) {
        return None;
    }
    let mut response = (
        axum::http::StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({
            "error": "an enrolled session key is required",
            "reason": "session_key_required",
            "credential_type": "attested_signature"
        })),
    )
        .into_response();
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthOutcome::Unauthorized);
    Some(response)
}

/// Classify the existing bearer fallback without changing the request body.
pub(super) fn authorize_request(
    req: &axum::extract::Request,
    policy: &quipu::http_auth::BearerPolicy,
    read_only: bool,
) -> (Option<String>, quipu::http_auth::Authorization) {
    let header = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // The render-aware policy: classifies writes from path and method itself and
    // treats POST /render as a protected read (never satisfied by open writes).
    let authorization = quipu::http_auth::authorize_http_bearers(
        req.uri().path(),
        req.method().as_str(),
        read_only,
        policy,
        header.as_deref(),
        quipu::time::epoch_secs(),
    );
    (header, authorization)
}

pub(super) fn bearer_policy(
    config: &quipu::config::ServerConfig,
) -> quipu::http_auth::BearerPolicy {
    let auth_policy = match quipu::http_auth::BearerPolicy::new(
        config.auth_token.clone(),
        config.previous_auth_token.clone(),
        config.previous_auth_token_expires_at_epoch_secs,
        quipu::time::epoch_secs(),
    ) {
        Ok(policy) => policy,
        Err(reason) => {
            eprintln!("error: invalid [quipu.server] bearer rotation configuration: {reason}");
            std::process::exit(2);
        }
    };
    if auth_policy.requires_auth() {
        eprintln!("write endpoints require a bearer token");
    }
    if let Some(expiry) = auth_policy.previous_expiry() {
        eprintln!("temporary previous bearer enabled until UTC epoch second {expiry}");
    } else if config.previous_auth_token.is_some() {
        eprintln!(
            "warning: expired previous bearer ignored; remove previous_auth_token and its expiry from configuration"
        );
    }

    let auth_policy = match config.crew_credentials_file.as_deref() {
        None => auth_policy,
        Some(path) => match load_registry(path) {
            Ok(registry) => {
                eprintln!(
                    "additive crew credential registry: {} entries",
                    registry.len()
                );
                auth_policy.with_named(registry)
            }
            Err(_)
                if config.read_auth == quipu::http_auth::ReadAuth::Bearer
                    || config.scoped_reads.is_some()
                    || config.scoped_writer_credentials_file.is_some()
                    || config.attest_gateway_credentials_file.is_some() =>
            {
                eprintln!("error: scoped credential authority unavailable; refusing startup");
                std::process::exit(2);
            }
            Err(_)
                if config.replication_credentials_file.is_some()
                    || config.scoped_replication.is_some() =>
            {
                eprintln!("error: writer registry cannot be checked for replication separation");
                std::process::exit(2);
            }
            Err(reason) => {
                eprintln!(
                    "warning: crew credential registry not activated: {reason}; shared bearer policy unchanged"
                );
                auth_policy
            }
        },
    };
    let auth_policy = auth_policy.with_read_auth(config).unwrap_or_else(|reason| {
        eprintln!("error: {reason}; refusing startup");
        std::process::exit(2);
    });
    let auth_policy = replication_policy(config, auth_policy).unwrap_or_else(|reason| {
        eprintln!("error: {reason}; refusing startup");
        std::process::exit(2);
    });
    let auth_policy = scoped_writer_policy(config, auth_policy).unwrap_or_else(|reason| {
        eprintln!("error: {reason}; refusing startup");
        std::process::exit(2);
    });
    attest_gateway_auth::policy(config, auth_policy).unwrap_or_else(|reason| {
        eprintln!("error: {reason}; refusing startup");
        std::process::exit(2);
    })
}

mod attest_gateway_auth;
#[cfg(test)]
#[path = "attest_gateway_http_tests.rs"]
mod attest_gateway_http_tests;
pub(super) mod replication_access;
#[path = "scoped_writer_auth.rs"]
mod scoped_writer_auth;
use scoped_writer_auth::scoped_writer_policy;

fn replication_policy(
    config: &quipu::config::ServerConfig,
    auth_policy: quipu::http_auth::BearerPolicy,
) -> Result<quipu::http_auth::BearerPolicy, &'static str> {
    let profile = config.scoped_replication.as_ref();
    let path = match (profile, config.replication_credentials_file.as_deref()) {
        (Some(_), Some(_)) => return Err("conflicting replication profiles"),
        (Some(scope), None) => {
            scope
                .policy
                .open_policy()
                .map_err(|_| "replication policy unavailable")?;
            Some(scope.credentials_file.as_str())
        }
        (None, path) => path,
    };
    match path {
        None => Ok(auth_policy),
        Some(path) => match load_registry(path) {
            Ok(registry)
                if !registry.is_empty()
                    && auth_policy.requires_auth()
                    && config.scoped_reads.is_none()
                    && config.replica.is_none()
                    && config.relay.is_none()
                    && !config.session_keys.required
                    && !config.read_only =>
            {
                let policy = auth_policy.with_replication_only(registry)?;
                Ok(match profile {
                    Some(scope) => policy.with_scoped_replication(scope.clone()),
                    None => policy,
                })
            }
            _ => Err("replication credential authority unavailable"),
        },
    }
}

pub(crate) fn load_registry(
    path: &str,
) -> Result<quipu::crew_credentials::CredentialRegistry, &'static str> {
    quipu::crew_credentials::CredentialRegistry::parse(&registry_bytes(path)?, "quipu")
}

fn registry_bytes(path: &str) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| "cannot open registry file")?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read registry file")?;
    Ok(bytes)
}

pub(super) async fn run_authorized(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    policy: &quipu::http_auth::BearerPolicy,
    authorization: quipu::http_auth::Authorization,
    header: Option<&str>,
) -> axum::response::Response {
    if let Some(principal) = policy.attest_gateway_principal(header) {
        return attest_gateway_auth::run(req, next, principal).await;
    }
    if let Some((principal, grant)) = policy.predicate_cas(header) {
        let mut req = req;
        req.extensions_mut().insert(grant.clone());
        return run_named_class(req, next, principal, "predicate-cas").await;
    }
    if let Some(principal) = policy.scoped_writer_principal(header) {
        return scoped_writer_auth::run_scoped(req, next, principal).await;
    }
    if authorization.generation == Some(quipu::http_auth::AuthGeneration::Named) {
        if let Some((profile, registry)) = policy.scoped_replication()
            && let Some(principal) = policy.replication_principal(header)
        {
            return replication_access::run(profile, registry, header, principal, req, next).await;
        }
        let principal = policy
            .replication_principal(header)
            .or_else(|| policy.named_principal(header))
            .expect("named authorization has a principal");
        run_named(req, next, principal).await
    } else {
        let identity = req
            .extensions()
            .get::<quipu::http_auth::AuthenticatedPrincipal>()
            .map(|p| quipu::transaction_auth::Identity {
                principal: p.as_str().to_owned(),
                credential_id: None,
                auth_class: "legacy_shared_bearer".to_owned(),
                attestation: Default::default(),
            });
        REQUEST_IDENTITY.scope(identity, next.run(req)).await
    }
}

pub(super) async fn run_named(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    principal: quipu::crew_credentials::CrewPrincipal,
) -> axum::response::Response {
    run_named_class(req, next, principal, "named_bearer").await
}

pub(super) async fn run_named_class(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
    principal: quipu::crew_credentials::CrewPrincipal,
    auth_class: &'static str,
) -> axum::response::Response {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let method = req.method().to_string();
    let endpoint = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or("unmatched", |p| p.as_str())
        .to_owned();
    let event = |phase: &str, status: Option<u16>| {
        serde_json::json!({
            "event": phase, "timestamp": quipu::time::now_iso(),
            "credential_request_id": id, "principal": principal.iri,
            "credential_id": principal.credential_id, "auth_class": auth_class,
            "method": method, "endpoint": endpoint, "status": status,
        })
    };
    eprintln!("{}", event("authenticated_request_start", None));
    req.extensions_mut()
        .insert(quipu::http_auth::AuthenticatedPrincipal::from_crew(
            &principal,
        ));
    req.extensions_mut().insert(principal.clone());
    let identity = quipu::transaction_auth::Identity {
        principal: principal.iri.clone(),
        credential_id: Some(principal.credential_id.clone()),
        auth_class: auth_class.to_owned(),
        attestation: Default::default(),
    };
    let response = REQUEST_IDENTITY.scope(Some(identity), next.run(req)).await;
    eprintln!(
        "{}",
        event(
            "authenticated_request_complete",
            Some(response.status().as_u16())
        )
    );
    response
}

#[cfg(test)]
mod tests {
    use axum::{Extension, Router, middleware, routing::post};
    use quipu::{crew_credentials::CrewPrincipal, http_auth::AuthenticatedPrincipal};

    #[tokio::test]
    async fn concurrent_named_requests_keep_owned_identity_across_blocking_dispatch() {
        async fn handler(Extension(p): Extension<AuthenticatedPrincipal>) -> String {
            let owned = p.as_str().to_owned();
            tokio::task::yield_now().await;
            tokio::task::spawn_blocking(move || owned).await.unwrap()
        }
        let router = |name: &'static str| {
            Router::new()
                .route(&format!("/{name}"), post(handler))
                .layer(middleware::from_fn(move |req, next| {
                    super::run_named(
                        req,
                        next,
                        CrewPrincipal {
                            iri: format!("urn:crew:{name}"),
                            credential_id: format!("{name}-1"),
                        },
                    )
                }))
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router("alice").merge(router("bob")))
                .await
                .unwrap();
        });
        let request = |name: &'static str| {
            tokio::task::spawn_blocking(move || {
                ureq::post(&format!("http://{address}/{name}"))
                    .set("x-actor", "urn:crew:impostor")
                    .call()
                    .unwrap()
                    .into_string()
                    .unwrap()
            })
        };
        let (a, b) = tokio::join!(request("alice"), request("bob"));
        server.abort();
        assert_eq!(a.unwrap(), "urn:crew:alice");
        assert_eq!(b.unwrap(), "urn:crew:bob");
    }
}

#[cfg(test)]
mod registry_tests {
    use quipu::http_auth::{AccessDecision, AuthGeneration, authorize_bearers};

    #[test]
    fn replication_startup_requires_valid_separate_authority() {
        use quipu::config::ServerConfig;
        use quipu::http_auth::BearerPolicy;
        use sha2::{Digest, Sha256};
        let registry = tempfile::NamedTempFile::new().unwrap();
        let config = ServerConfig {
            replication_credentials_file: Some(registry.path().to_string_lossy().into_owned()),
            ..Default::default()
        };
        let writer = || BearerPolicy::new(Some("writer-fixture".into()), None, None, 1).unwrap();
        // Missing, malformed and empty registries must not leave an open fallback.
        assert!(super::replication_policy(&config, writer()).is_err());
        std::fs::write(registry.path(), b"{\"version\":1,\"credentials\":[]}").unwrap();
        assert!(super::replication_policy(&config, writer()).is_err());
        std::fs::write(registry.path(), serde_json::json!({"version":1,"credentials":[{
            "credential_id":"standby-fixture", "principal":"urn:standby:fixture",
            "audience":"quipu", "token_sha256":format!("{:x}", Sha256::digest(b"replica-fixture"))
        }]}).to_string()).unwrap();
        assert!(super::replication_policy(&config, writer()).is_ok());
        let open = BearerPolicy::new(None, None, None, 1).unwrap();
        assert!(super::replication_policy(&config, open).is_err());
        let collision = BearerPolicy::new(Some("replica-fixture".into()), None, None, 1).unwrap();
        assert!(super::replication_policy(&config, collision).is_err());
        let mut incompatible = config.clone();
        incompatible.read_only = true;
        assert!(super::replication_policy(&incompatible, writer()).is_err());
        incompatible = config.clone();
        incompatible.session_keys.required = true;
        assert!(super::replication_policy(&incompatible, writer()).is_err());
        incompatible = config.clone();
        incompatible.replica = Some(quipu::config::ReplicaConfig {
            primary_url: "https://primary.example.invalid".into(),
            expected_store_id: Some("urn:store:fixture".into()),
        });
        assert!(super::replication_policy(&incompatible, writer()).is_err());
        incompatible = config.clone();
        incompatible.relay = Some(quipu::config::RelayConfig {
            max_staleness_ms: None,
            upstream_url: "https://primary.example.invalid".into(),
            upstream_credential_file: None,
            upstream_store_id: "urn:store:fixture".into(),
            upstream_key: "00".repeat(32),
            graphs: vec!["urn:graph:fixture".into()],
            context_graphs: vec![],
        });
        assert!(super::replication_policy(&incompatible, writer()).is_err());
        incompatible = config.clone();
        incompatible.replication_credentials_file = Some("/absent/private-fixture-registry".into());
        assert!(super::replication_policy(&incompatible, writer()).is_err());
    }

    #[test]
    fn invalid_optional_registry_preserves_shared_policy() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), b"not JSON").unwrap();
        let config = quipu::config::ServerConfig {
            auth_token: Some("shared-test-token".into()),
            crew_credentials_file: Some(temp.path().to_string_lossy().into_owned()),
            ..Default::default()
        };
        let policy = super::bearer_policy(&config);
        let result = authorize_bearers(true, false, &policy, Some("Bearer shared-test-token"), 1);
        assert_eq!(result.decision, AccessDecision::Allow);
        assert_eq!(result.generation, Some(AuthGeneration::Current));
        assert_eq!(
            authorize_bearers(true, false, &policy, Some("Bearer invalid"), 1).decision,
            AccessDecision::Unauthorized
        );
    }
}

#[cfg(test)]
#[path = "transaction_auth_tests.rs"]
mod transaction_auth_tests;

/// Public identity data only, selected by the verified request context.
/// A shared/named bearer or caller headers cannot manufacture a key identity.
pub(super) async fn session_identity() -> axum::response::Response {
    use axum::response::IntoResponse;
    match request_identity() {
        Some(identity) if identity.auth_class == "attested_session" => {
            let session = identity.attestation.0.as_ref().map(|p| p.session.clone());
            axum::Json(serde_json::json!({
                "authenticated": true, "principal": identity.principal,
                "key_id": identity.credential_id, "session": session,
                "auth_class": identity.auth_class
            }))
            .into_response()
        }
        _ => (
            axum::http::StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({
                "error": "identity requires an enrolled session key", "authenticated": false
            })),
        )
            .into_response(),
    }
}

/// Runs outside CORS so its automatic OPTIONS response cannot bypass strict auth.
pub(super) async fn strict_preflight(
    required: bool,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if required && req.method() == axum::http::Method::OPTIONS {
        let mut response = (
            axum::http::StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({"reason": "session_key_required"})),
        )
            .into_response();
        response
            .extensions_mut()
            .insert(quipu::request_usage::AuthOutcome::Unauthorized);
        return response;
    }
    next.run(req).await
}

#[cfg(test)]
mod preflight_tests {
    use axum::{Router, middleware, routing::get};
    use tower_http::cors::{Any, CorsLayer};

    #[tokio::test]
    async fn strict_profile_refuses_cors_shortcut_and_legacy_retains_preflight() {
        for required in [false, true] {
            let app = Router::new()
                .route("/health", get(|| async { "ok" }))
                .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any))
                .layer(middleware::from_fn(move |req, next| {
                    super::strict_preflight(required, req, next)
                }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let status = tokio::task::spawn_blocking(move || {
                let response = ureq::request("OPTIONS", &format!("http://{address}/health"))
                    .set("Origin", "https://example.test")
                    .set("Access-Control-Request-Method", "GET")
                    .call();
                let status = match response {
                    Ok(r) | Err(ureq::Error::Status(_, r)) => r.status(),
                    Err(e) => panic!("{e}"),
                };
                assert_eq!(
                    ureq::get(&format!("http://{address}/health"))
                        .call()
                        .unwrap()
                        .status(),
                    200
                );
                status
            })
            .await
            .unwrap();
            server.abort();
            assert_eq!(status, if required { 401 } else { 200 });
        }
    }
}

#[cfg(test)]
#[path = "scoped_writer_tests.rs"]
mod scoped_writer_tests;
