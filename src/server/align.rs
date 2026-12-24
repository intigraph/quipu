//! HTTP transport for operator-driven cross-graph concept alignment (aegis-5qmg3r).
//!
//! These handlers call the same `tool_align_*` functions the MCP tools call, so
//! the two surfaces cannot diverge in implementation. What they do NOT share is
//! their arguments, which is why each surface still guards its own inputs — see
//! the module docs on `src/mcp/align.rs`.
//!
//! `propose` and `decide` are READS; `apply` is the only one that writes, and its
//! signature is `&mut Store`. `decide` touches no store. `propose` takes `&Store`
//! but does NOT run on the WAL read pool: its handler holds the writer
//! connection (see `align_propose`).

use axum::{Json, Router, extract::State, routing::post};
use serde_json::Value as JsonValue;

use super::{
    SharedStore,
    base::{AppError, blocking},
};

pub(crate) fn routes() -> Router<SharedStore> {
    Router::new()
        .route("/align/propose", post(align_propose))
        .route("/align/decide", post(align_decide))
        .route("/align/apply", post(align_apply))
}

/// READ — but on the WRITER connection, not the read pool. It writes nothing. It
/// enumerates two graphs in several statements with no transaction around them,
/// and holding the writer keeps this process from committing between them, so the
/// candidates and their `expected_version` describe one state. A pooled reader
/// would need its own read transaction to give the same guarantee. The cost is
/// that a proposal waits for, and delays, writes.
async fn align_propose(
    State(store): State<SharedStore>,
    Json(input): Json<JsonValue>,
) -> Result<Json<JsonValue>, AppError> {
    blocking(move || {
        let st = store.lock();
        Ok(Json(super::input_fields::annotate(
            "quipu_align_propose",
            &input,
            quipu::tool_align_propose(&st, &input)?,
        )))
    })
    .await
}

/// READ — touches no store at all.
async fn align_decide(Json(input): Json<JsonValue>) -> Result<Json<JsonValue>, AppError> {
    blocking(move || {
        Ok(Json(super::input_fields::annotate(
            "quipu_align_decide",
            &input,
            quipu::tool_align_decide(&input)?,
        )))
    })
    .await
}

/// WRITE — the only alignment route that mutates the store.
async fn align_apply(
    State(store): State<SharedStore>,
    Json(input): Json<JsonValue>,
) -> Result<Json<JsonValue>, AppError> {
    blocking(move || {
        let mut st = store.lock();
        Ok(Json(super::input_fields::annotate(
            "quipu_align_apply",
            &input,
            quipu::tool_align_apply(&mut st, &input)?,
        )))
    })
    .await
}
