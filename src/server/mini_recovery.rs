//! Recovery controls for the authenticated principal of this served owner.
#![cfg(unix)]
use super::{
    SharedStore,
    admission::{read_blocking, write_blocking},
};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use quipu::{http_auth::AuthenticatedPrincipal, store::graph_owner::mini_fork::recovery};
use serde::Deserialize;
#[cfg(test)]
#[path = "mini_recovery_tests.rs"]
mod tests;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    owner: String,
    log_epoch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    owner: String,
    log_epoch: String,
    name: String,
    seconds: Option<u32>,
    token: Option<String>,
}

pub(super) fn routes() -> Router<SharedStore> {
    Router::new()
        .route("/mini/list", post(list))
        .route("/mini/recover", post(acquire))
        .route("/mini/hold", post(hold))
        .route("/mini/promote", post(promote_mini))
}

fn denied() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"owner authentication required"})),
    )
        .into_response()
}

async fn list(
    State(store): State<SharedStore>,
    identity: Option<Extension<AuthenticatedPrincipal>>,
    Json(input): Json<Scope>,
) -> Response {
    if identity.is_none() {
        return denied();
    }
    read_blocking(move || {
        Ok(Json(recovery::list(
            &store.read(),
            &input.owner,
            &input.log_epoch,
        )?))
    })
    .await
    .into_response()
}

async fn acquire(
    State(store): State<SharedStore>,
    identity: Option<Extension<AuthenticatedPrincipal>>,
    Json(input): Json<Recovery>,
) -> Response {
    let Some(Extension(principal)) = identity else {
        return denied();
    };
    write_blocking(move || {
        Ok(Json(recovery::acquire(
            &mut store.lock(),
            &input.owner,
            &input.log_epoch,
            &input.name,
            principal.as_str(),
            input.seconds.unwrap_or(300),
        )?))
    })
    .await
    .into_response()
}

async fn hold(
    State(store): State<SharedStore>,
    identity: Option<Extension<AuthenticatedPrincipal>>,
    Json(input): Json<Recovery>,
) -> Response {
    if identity.is_none() {
        return denied();
    }
    write_blocking(move || {
        recovery::hold(
            &mut store.lock(),
            &input.owner,
            &input.log_epoch,
            &input.name,
            input.token.as_deref().unwrap_or(""),
        )?;
        Ok(Json(
            json!({"schema":"quipu-mini-recovery-hold/v1", "name":input.name}),
        ))
    })
    .await
    .into_response()
}

async fn promote_mini(
    State(store): State<SharedStore>,
    Json(request): Json<quipu::client_changeset::master::promotion::Request>,
) -> Response {
    use quipu::client_changeset::master::promotion;
    let Some(archives) = std::env::var("QUIPU_MINI_ARCHIVES")
        .ok()
        .and_then(|value| serde_json::from_str::<promotion::Archives>(&value).ok())
    else {
        return denied();
    };
    write_blocking(move || {
        Ok(Json(promotion::promote(
            &mut store.lock(),
            &archives,
            &request,
        )?))
    })
    .await
    .into_response()
}
