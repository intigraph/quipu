//! Predicate-scoped compare-and-append. No SPARQL, caller metadata or write IDs.
use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use quipu::writer_scope::cas::{CasScope, Receipt, Request};
use serde_json::json;

use crate::{SharedStore, admission, base::AppError};

type Policies = Arc<BTreeMap<String, CasScope>>;

pub(crate) fn configure(
    routes: axum::Router<SharedStore>,
    config: &quipu::config::ServerConfig,
) -> axum::Router<SharedStore> {
    routes.layer(Extension(Policies::new(config.update_cas.clone())))
}

pub(super) async fn post(
    State(store): State<SharedStore>,
    policies: Option<Extension<Policies>>,
    headers: HeaderMap,
    body: Result<Json<Request>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, AppError> {
    let Json(request) = match body {
        Ok(body) if !headers.contains_key("x-quipu-write-id") => body,
        Ok(_) => return Ok(StatusCode::BAD_REQUEST.into_response()),
        Err(error) => return Ok(error.status().into_response()),
    };
    admission::write_blocking(move || {
        let policy = policies.as_ref().and_then(|p| p.0.get(&request.graph));
        Ok(match apply(&store, &request, policy) {
            Ok(receipt) => Json(receipt).into_response(),
            Err(quipu::Error::ConditionalWriteConflict) => {
                (StatusCode::CONFLICT, Json(json!({"error":"conflict"}))).into_response()
            }
            Err(error) => {
                let status = AppError::from(error).into_response().status();
                (status, Json(json!({"error":"refused"}))).into_response()
            }
        })
    })
    .await
}

fn apply(
    store: &SharedStore,
    request: &Request,
    policy: Option<&CasScope>,
) -> quipu::Result<Receipt> {
    if !quipu::writer_scope::is_scoped_request() {
        return Err(quipu::Error::PolicyDenied("scoped writer required".into()));
    }
    #[cfg(unix)]
    if let Some(router) = super::update_route::router() {
        use quipu::store::graph_owner::SetTarget;
        let graphs = std::collections::BTreeSet::from([Some(request.graph.clone())]);
        if let SetTarget::Routed(key) = router.target_graphs(&graphs)? {
            let owner = router
                .routed_owner(key)
                .ok_or_else(|| quipu::Error::PolicyDenied("owner unavailable".into()))?;
            return owner.compare_and_append(request, policy);
        }
    }
    store.lock().compare_and_append(request, policy)
}
