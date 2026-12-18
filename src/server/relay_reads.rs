//! Read admission and response evidence for the exact local snapshot.
use super::Relay;
use crate::base::AppError;
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Evidence {
    revision: Option<String>,
    cursor: Option<i64>,
    time: Option<String>,
    bound: Option<u64>,
}

impl Evidence {
    pub(super) fn attach(self, mut response: Response) -> Response {
        for (name, value) in [
            ("x-quipu-shapes-revision", self.revision),
            (
                "x-quipu-replica-source-tx",
                self.cursor.map(|n| n.to_string()),
            ),
            ("x-quipu-replica-source-time", self.time),
            (
                "x-quipu-relay-staleness-ms",
                self.bound.map(|n| n.to_string()),
            ),
        ] {
            response.headers_mut().insert(
                name,
                value
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| axum::http::HeaderValue::from_static("unknown")),
            );
        }
        response
    }

    fn readiness(&self, max: Option<u64>) -> Option<&'static str> {
        match (self.cursor, self.bound, max) {
            (None, _, _) => Some("bootstrap_incomplete"),
            (_, None, _) => Some("staleness_unknown"),
            (_, _, None) => Some("max_staleness_unconfigured"),
            (_, Some(age), Some(limit)) if age > limit => Some("max_staleness_exceeded"),
            _ => None,
        }
    }
}

pub(crate) fn outside() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({"reason":"outside_replica_scope",
        "error":"dataset cannot be served by this relay, use the primary"})),
    )
        .into_response()
}

fn unavailable(reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"ready":false,"reason":reason})),
    )
        .into_response()
}

fn minimum(headers: &HeaderMap) -> Result<Option<i64>, ()> {
    let mut values = headers.get_all("x-quipu-min-source-tx").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    let text = value.to_str().map_err(|_| ())?;
    if values.next().is_some() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    text.parse().map(Some).map_err(|_| ())
}

impl Relay {
    // Take the applier lock before pinning SQLite so a proof cannot race
    // ahead of the data. Release it before evaluating a potentially long read.
    fn snapshot(
        &self,
        store: &quipu::Store,
        serve: impl FnOnce(&Evidence) -> Result<Response, AppError>,
    ) -> Result<Response, AppError> {
        let applier = self.applier.lock();
        store.query_snapshot(|_| {
            let position = applier.relay_position(store, &self.upstream_store_id);
            let bound = applier.freshness(self.now_ms()).staleness_bound_ms;
            let revision = applier.relay_shapes_revision(store)?;
            drop(applier);
            if self.failed.load(std::sync::atomic::Ordering::Acquire) || position.is_err() {
                return Ok(Evidence::default().attach(unavailable("rebuild")));
            }
            let (cursor, time) = position
                .ok()
                .flatten()
                .map_or((None, None), |(tx, t)| (Some(tx), t));
            if cursor.is_some() && revision.is_none() {
                return Ok(Evidence::default().attach(unavailable("shapes_revision_unknown")));
            }
            let evidence = Evidence {
                revision,
                cursor,
                time,
                bound,
            };
            let response = serve(&evidence)?;
            Ok(evidence.attach(response))
        })?
    }

    // Downstream coverage must never re-sign an unverified local table.
    pub(crate) fn with_verified_shapes<T>(
        &self,
        store: &quipu::Store,
        poll: impl FnOnce() -> quipu::Result<T>,
    ) -> quipu::Result<T> {
        let applier = self.applier.lock();
        store.query_snapshot(|_| {
            if self.failed.load(std::sync::atomic::Ordering::Acquire)
                || applier
                    .relay_position(store, &self.upstream_store_id)?
                    .is_none()
                || applier.relay_shapes_revision(store)?.is_none()
            {
                return Err(quipu::Error::InvalidValue("shapes_revision_unknown".into()));
            }
            drop(applier);
            poll()
        })?
    }

    pub(crate) fn ready(&self, store: &quipu::Store) -> Response {
        self.snapshot(store, |e| {
            Ok(match e.readiness(self.max_staleness_ms) {
                Some(reason) => unavailable(reason),
                None => Json(
                    json!({"ready":true,"source_tx":e.cursor,"source_time":e.time,
                "shapes_revision":e.revision,"staleness_ms":e.bound}),
                )
                .into_response(),
            })
        })
        .unwrap_or_else(|_| unavailable("snapshot_unavailable"))
    }

    pub(crate) fn query(
        &self,
        store: &quipu::Store,
        input: &Value,
        headers: &HeaderMap,
        run: impl FnOnce(&quipu::Store) -> Result<Response, AppError>,
    ) -> Result<Response, AppError> {
        self.snapshot(store, |e| {
            match quipu::sparql::check_relay_scope(store, input, &self.graphs) {
                Ok(()) => {}
                Err(quipu::Error::InvalidValue(error)) => {
                    return Ok((
                        StatusCode::BAD_REQUEST,
                        Json(json!({"reason":"unsupported_relay_field","error":error})),
                    )
                        .into_response());
                }
                Err(_) => return Ok(outside()),
            }
            let mut revisions = headers.get_all("x-quipu-require-shapes-revision").iter();
            if let Some(v) = revisions.next()
                && (revisions.next().is_some()
                    || v.to_str().ok() != e.revision.as_deref()
                    || e.revision.is_none())
            {
                return Ok((
                    StatusCode::CONFLICT,
                    Json(json!({"reason":"shapes_revision_mismatch"})),
                )
                    .into_response());
            }
            let Ok(min) = minimum(headers) else {
                return Ok((
                    StatusCode::BAD_REQUEST,
                    Json(json!({"reason":"invalid_min_source_tx"})),
                )
                    .into_response());
            };
            if min.is_some_and(|t| e.cursor.is_none_or(|c| c < t)) {
                return Ok((
                    StatusCode::CONFLICT,
                    Json(json!({"reason":"min_source_tx_not_covered",
                    "source_tx":e.cursor})),
                )
                    .into_response());
            }
            if e.cursor.is_none() {
                return Ok(unavailable("bootstrap_incomplete"));
            }
            run(store)
        })
    }
}
