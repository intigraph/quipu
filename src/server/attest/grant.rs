use super::*;
use axum::{
    body::Bytes,
    http::{StatusCode, Uri, header},
    response::IntoResponse,
};
use quipu::attest_gateway::terms::GrantQuery;

pub(super) async fn lookup(
    State(s): State<SharedStore>,
    uri: Uri,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, StatusCode> {
    if !s.attest_grant_http || gate(&s).is_err() {
        return Err(StatusCode::FORBIDDEN);
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    // Serde also accepts positional arrays for structs. Require a JSON object.
    if uri.query().is_some() || body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let query: GrantQuery = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let terms = read_blocking(move || Ok(s.read().attest_grant_terms(query)?))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], axum::Json(terms)))
}
