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
    cursor: Option<i64>,
    time: Option<String>,
    bound: Option<u64>,
}

impl Evidence {
    pub(super) fn attach(self, mut response: Response) -> Response {
        for (name, value) in [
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

    fn check_minimum(&self, headers: &HeaderMap) -> Option<Response> {
        let Ok(min) = minimum(headers) else {
            return Some(
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"reason":"invalid_min_source_tx"})),
                )
                    .into_response(),
            );
        };
        if min.is_some_and(|t| self.cursor.is_none_or(|c| c < t)) {
            return Some(
                (
                    StatusCode::CONFLICT,
                    Json(json!({"reason":"min_source_tx_not_covered",
                    "source_tx":self.cursor})),
                )
                    .into_response(),
            );
        }
        None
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
            drop(applier);
            if self.failed.load(std::sync::atomic::Ordering::Acquire) || position.is_err() {
                return Ok(Evidence::default().attach(unavailable("rebuild")));
            }
            let (cursor, time) = position
                .ok()
                .flatten()
                .map_or((None, None), |(tx, t)| (Some(tx), t));
            let evidence = Evidence {
                cursor,
                time,
                bound,
            };
            let response = serve(&evidence)?;
            Ok(evidence.attach(response))
        })?
    }

    pub(crate) fn ready(&self, store: &quipu::Store) -> Response {
        self.snapshot(store, |e| {
            Ok(match e.readiness(self.max_staleness_ms) {
                Some(reason) => unavailable(reason),
                None => Json(
                    json!({"ready":true,"source_tx":e.cursor,"source_time":e.time,
                "staleness_ms":e.bound}),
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
            if let Some(response) = e.check_minimum(headers) {
                return Ok(response);
            }
            if e.cursor.is_none() {
                return Ok(unavailable("bootstrap_incomplete"));
            }
            run(store)
        })
    }
}

pub(crate) async fn search(
    state: axum::extract::State<crate::SharedStore>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Result<Response, AppError> {
    let Some(relay) = state.0.relay.clone() else {
        return crate::tools::search(state, Json(input)).await;
    };
    crate::admission::read_blocking(move || {
        let store = state.0.read();
        relay.snapshot(&store, |e| {
            if input["mode"] != "keyword" {
                return Ok((
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"reason":"requires_primary","fallback":"main"})),
                )
                    .into_response());
            }
            if !relay.keyword_scope(&input) {
                return Ok(outside());
            }
            if let Some(response) = e.check_minimum(&headers) {
                return Ok(response);
            }
            if e.cursor.is_none()
                || !store.search_config().keyword
                || store.search_config().parallel
                || !store.attachments().is_empty()
                || !matches!(store.lexical_progress(), Ok(Some(p)) if p.complete)
            {
                return Ok(unavailable("index_unknown"));
            }
            Ok(Json(quipu::tool_search(&store, &input)?).into_response())
        })
    })
    .await
}

impl Relay {
    fn keyword_scope(&self, input: &Value) -> bool {
        let Some(fields) = input.as_object() else {
            return false;
        };
        if fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "query"
                    | "mode"
                    | "limit"
                    | "fields"
                    | "require_complete"
                    | "verbose"
                    | "graph"
                    | "graphs"
            )
        }) {
            return false;
        }
        let admitted = |value: &Value| {
            let Some(iri) = value.as_str() else {
                return false;
            };
            let graph = match iri {
                quipu::schema::ROOT_GRAPH_IRI => quipu::asof_share::ROOT,
                "all" | "ROOT" => return false,
                _ => iri,
            };
            self.graphs.iter().any(|g| g == graph)
        };
        match (input.get("graph"), input.get("graphs")) {
            (Some(g), None) => admitted(g),
            (None, Some(Value::Array(gs))) => !gs.is_empty() && gs.iter().all(admitted),
            _ => false,
        }
    }
}
