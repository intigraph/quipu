//! Bounded refusal diagnostics at the outer /knot response boundary.
use axum::{body::Body, response::Response};
use serde_json::{Value, json};

/// Static vocabulary only: never derive a log label from request/error text.
#[derive(Clone, Copy)]
pub(crate) struct Reason(&'static str);

impl Reason {
    pub(crate) fn from_error(error: &quipu::Error) -> Self {
        Self(match error {
            quipu::Error::ValidationFailed { .. } => "validation_failed",
            quipu::Error::PolicyDenied(_) => "policy_denied",
            quipu::Error::CannotVerify(_) => "cannot_verify",
            quipu::Error::InvalidValue(message) if message.starts_with("unknown graph:") => {
                "unknown_graph"
            }
            quipu::Error::InvalidValue(message)
                if message.starts_with("graph ")
                    && message.contains("interned but not registered") =>
            {
                "graph_not_registered"
            }
            quipu::Error::InvalidValue(_) => "invalid_value",
            quipu::Error::GraphMoved { .. } => "graph_moved",
            quipu::Error::Serialization(_) => "serialization_failed",
            quipu::Error::ConditionalWriteConflict => "revision_conflict",
            quipu::Error::QueryTimeout { .. } => "query_timeout",
            quipu::Error::RequestTimeout { .. } => "request_timeout",
            quipu::Error::QueryComplexity { .. } => "query_complexity",
            quipu::Error::UnanchoredScan { .. } => "unanchored_scan",
            quipu::Error::GroupByOverBudget { .. } => "query_over_budget",
            quipu::Error::ReadAdmissionShed { .. } => "read_not_started",
            _ => "request_failed",
        })
    }

    fn for_status(status: u16) -> Self {
        Self(match status {
            400 => "bad_request",
            401 => "authentication_required",
            403 => "access_denied",
            404 => "not_found",
            405 => "method_not_allowed",
            408 => "request_timeout",
            409 => "conflict",
            413 => "payload_too_large",
            415 => "unsupported_media_type",
            422 => "unprocessable_request",
            429 => "rate_limited",
            _ => "client_error",
        })
    }
}

pub(crate) async fn annotate(endpoint: &str, response: Response, id: u64) -> Response {
    let (response, log) = prepare(endpoint, response, id).await;
    if let Some(log) = log {
        eprintln!("{}", super::query_usage::with_process_id(log.to_string()));
    }
    response
}

async fn prepare(endpoint: &str, response: Response, id: u64) -> (Response, Option<Value>) {
    if endpoint != "/knot" || !response.status().is_client_error() {
        return (response, None);
    }
    let status = response.status().as_u16();
    let reason = response
        .extensions()
        .get::<Reason>()
        .copied()
        .unwrap_or_else(|| Reason::for_status(status));
    let (mut parts, body) = response.into_parts();
    // Normal errors remain compatible; oversized or non-JSON bodies become a
    // bounded diagnostic. Never inspect or log the incoming Turtle/headers.
    let bytes = axum::body::to_bytes(body, 65_536).await;
    let mut body = bytes
        .as_ref()
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"error": "knot request refused"}));
    body["reason_code"] = reason.0.into();
    body["request_id"] = id.into();
    if bytes.is_err() {
        body["diagnostic_truncated"] = true.into();
    }
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    parts.headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    let log = json!({"event": "knot_refused", "request_id": id,
        "path": "/knot", "status": status, "reason_code": reason.0});
    (
        Response::from_parts(parts, Body::from(body.to_string())),
        Some(log),
    )
}

#[cfg(test)]
#[path = "knot_refusal_tests.rs"]
mod tests;
