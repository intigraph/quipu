//! A bearer in this registry can reach only two native signature operations.
use axum::{http::StatusCode, response::IntoResponse};
use quipu::http_auth::BearerPolicy;

pub(super) fn policy(
    config: &quipu::config::ServerConfig,
    policy: BearerPolicy,
) -> Result<BearerPolicy, &'static str> {
    let Some(path) = config.attest_gateway_credentials_file.as_deref() else {
        return Ok(policy);
    };
    if !config.attest_http
        || config.read_only
        || config.scoped_reads.is_some()
        || config.replica.is_some()
        || config.relay.is_some()
        || config.session_keys.required
    {
        return Err("attest gateway profile is incompatible or native attest HTTP is disabled");
    }
    policy.with_attest_gateways(super::load_registry(path)?)
}

pub(super) async fn run(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    principal: quipu::crew_credentials::CrewPrincipal,
) -> axum::response::Response {
    if req.uri().query().is_some()
        || quipu::attest_gateway::Operation::for_route(req.method().as_str(), req.uri().path())
            .is_none()
    {
        return (StatusCode::FORBIDDEN, "attest gateway route denied").into_response();
    }
    super::run_named_class(req, next, principal, "attest_gateway").await
}
