use super::{SharedStore, auth_guard, process_pool, scoped_reads};
use axum::{
    Router,
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};

use quipu::graph_catalog::GraphSetCatalog;
use serde_json::{Value, json};

#[derive(Clone)]
pub(super) struct SplitAsk;

pub(crate) const COVERAGE: &str = "ROOT and local graphs only";

pub(crate) fn foreign(catalog: &GraphSetCatalog, graph: &str) -> Option<String> {
    // Unlisted graphs remain on the legacy writer.
    catalog
        .owner_key(graph)
        .filter(|owner| *owner != quipu::schema::ROOT_GRAPH_IRI)
        .map(|owner| format!("graph {graph} belongs to owner {owner}"))
}

pub(crate) fn incomplete(reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(json!({"error": reason, "outcome": "incomplete-read"})),
    )
        .into_response()
}

/// Fence before proxying, SSE headers or upgrade. The projection body and
/// individual subscriptions are also checked at their native decoding sites.
async fn guard_local_readers(
    axum::extract::State(store): axum::extract::State<SharedStore>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    match path {
        "/ask" => {
            #[cfg(unix)]
            if store.central_reads.get().is_some() || store.local_catalog.get().is_some() {
                let mut req = req;
                req.extensions_mut().insert(SplitAsk);
                return next.run(req).await;
            }
            return incomplete(
                "local /ask cannot verify graph owners; use central /query with explicit FROM or GRAPH",
            );
        }
        "/events" | "/events/stream"
            if store.local_catalog.get().is_none()
                && !url::form_urlencoded::parse(
                    req.uri().query().unwrap_or_default().as_bytes(),
                )
                .any(|(key, _)| key == "graph") =>
        {
            return next.run(req).await;
        }
        "/projections" | "/changes" | "/changes/stream" | "/feed/ws" | "/events/graph"
        | "/events/stream" | "/events" => {}
        _ => return next.run(req).await,
    }
    let Some(catalog) = store.local_catalog.get() else {
        return incomplete("local graph owner catalog unavailable");
    };
    for (key, graph) in
        url::form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
    {
        if key == "graph"
            && let Some(reason) = foreign(catalog, &graph)
        {
            return incomplete(&reason);
        }
    }
    let mut response = next.run(req).await;
    response.headers_mut().insert(
        "x-quipu-coverage",
        axum::http::HeaderValue::from_static(COVERAGE),
    );
    response
}

/// Old records can remain in the local log after a graph moves. Apply the
/// same selection to pull pages, catch-up and live ring pages before framing.
pub(crate) fn local_changes(store: &SharedStore, body: &mut Value) {
    if store.local_catalog.get().is_none() {
        return;
    }
    body["coverage"] = json!(COVERAGE);
    if let Some(records) = body["records"].as_array_mut() {
        LocalRecords::default().retain(store, records);
    }
}

/// [`local_changes`]'s selection over records that arrive in batches: a
/// transaction's numbering carries on from one batch to the next.
#[derive(Default)]
pub(crate) struct LocalRecords {
    tx: Option<i64>,
    sequence: usize,
}

impl LocalRecords {
    pub(crate) fn retain(&mut self, store: &SharedStore, records: &mut Vec<Value>) {
        let Some(catalog) = store.local_catalog.get() else {
            return;
        };
        records.retain_mut(|r| {
            if !r["graph"]
                .as_str()
                .is_some_and(|g| catalog.member_is_routed(g) != Some(true))
            {
                return false;
            }
            if self.tx != r["tx"].as_i64() {
                self.tx = r["tx"].as_i64();
                self.sequence = 0;
            }
            r["sequence"] = json!(self.sequence);
            self.sequence += 1;
            true
        });
    }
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
        routes.layer(axum::middleware::from_fn_with_state(
            scoped_source.clone(),
            guard_local_readers,
        ))
    } else {
        routes
    };
    auth_guard::layer(
        scoped_reads::guard(routes, scoped_profile, scoped_source),
        auth,
    )
}
