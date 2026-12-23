use super::{SharedStore, auth_guard, process_pool, scoped_reads};
use axum::{
    Router,
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};

/// A local log, materialized projection or stored query cannot prove coverage
/// of routed owners. Refuse before proxying, SSE headers or a WebSocket upgrade.
async fn guard_local_readers(req: Request, next: Next) -> Response {
    let reason = match req.uri().path() {
        "/ask" => {
            "local /ask cannot verify graph owners; use central /query with explicit FROM or GRAPH"
        }
        "/projections" => "local projections cannot verify graph owners on a split server",
        "/changes" | "/changes/stream" | "/feed/ws" | "/events/graph" => {
            "local feed cannot verify graph owners on a split server"
        }
        "/events/stream"
            if url::form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
                .any(|(key, _)| key == "graph") =>
        {
            "local event stream cannot verify graph owners on a split server"
        }
        _ => return next.run(req).await,
    };
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({"error": reason, "outcome": "incomplete-read"})),
    )
        .into_response()
}

/// The protection stack around [`super::api_routes`], innermost first: worker-pool
/// proxying, local reader restrictions, scoped reads, then authentication. A proxied worker
/// request therefore cannot bypass the scoped guard, and the guard only ever
/// sees authenticated identity evidence.
pub(super) fn protected_app(
    routes: Router<SharedStore>,
    workers: &process_pool::ProcessPool,
    graph_sets_enabled: bool,
    scoped_profile: Option<(quipu::read_authorization::profile::ScopedReadConfig, String)>,
    scoped_source: SharedStore,
    auth: auth_guard::Config,
) -> Router<SharedStore> {
    let routes = process_pool::route(routes, workers);
    // Owners can be active even when central reads are disabled.
    let routes = if graph_sets_enabled {
        routes.layer(axum::middleware::from_fn(guard_local_readers))
    } else {
        routes
    };
    auth_guard::layer(
        scoped_reads::guard(routes, scoped_profile, scoped_source),
        auth,
    )
}
