//! A restricted credential is a separate lane, never an additive operator key.
use axum::{http::StatusCode, response::IntoResponse};
use quipu::http_auth::BearerPolicy;

pub(super) fn scoped_writer_policy(
    config: &quipu::config::ServerConfig,
    policy: BearerPolicy,
) -> Result<BearerPolicy, &'static str> {
    let Some(path) = config.scoped_writer_credentials_file.as_deref() else {
        return Ok(policy);
    };
    // These profiles have other identity/mutation admission contracts. Refuse
    // unsupported combinations instead of silently selecting the weaker lane.
    if !policy.requires_auth()
        || config.scoped_reads.is_some()
        || config.replica.is_some()
        || config.relay.is_some()
        || config.session_keys.required
    {
        return Err("scoped writer profile is incompatible or lacks operator authentication");
    }
    policy.with_scoped_writers(quipu::crew_credentials::CredentialRegistry::parse_scoped(
        &registry_bytes(path)?,
        "quipu",
    )?)
}

pub(super) async fn run_scoped(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    principal: quipu::crew_credentials::CrewPrincipal,
) -> axum::response::Response {
    let path = req.uri().path();
    if quipu::http_auth::is_write_request(path, req.method().as_str())
        && (req.method() != axum::http::Method::POST
            || path == "/set"
            || quipu::writer_scope::WriteOperation::for_route(path).is_none())
    {
        return (StatusCode::FORBIDDEN, "scoped writer route denied").into_response();
    }
    super::run_named_class(req, next, principal, "scoped_named_bearer").await
}

pub(super) fn registry_bytes(path: &str) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| "cannot open registry file")?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read registry file")?;
    Ok(bytes)
}
