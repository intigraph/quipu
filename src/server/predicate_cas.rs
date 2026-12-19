//! Only the credential adapter can install a verified predicate grant.
use super::{SharedStore, admission::write_blocking, base::AppError};
use axum::{Extension, Json, extract::State};
use quipu::crew_credentials::{CrewPrincipal, PredicateGrant};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Current {
    subject: String,
    predicate: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cas {
    subject: String,
    predicate: String,
    expected: Value,
    value: Value,
}

pub(super) async fn current(
    State(store): State<SharedStore>,
    Extension(grant): Extension<PredicateGrant>,
    Json(input): Json<Current>,
) -> Result<Json<Value>, AppError> {
    write_blocking(move || {
        let head = grant.current(&store.lock(), &input.subject, &input.predicate)?;
        Ok(Json(head.map_or(
            Value::Null,
            |(value, tx)| json!({"value":value,"fact_tx":tx}),
        )))
    })
    .await
}

pub(super) async fn cas(
    State(store): State<SharedStore>,
    Extension(grant): Extension<PredicateGrant>,
    Extension(principal): Extension<CrewPrincipal>,
    Json(input): Json<Cas>,
) -> Result<Json<Value>, AppError> {
    let expected = if input.expected == "absent" {
        None
    } else {
        Some(
            input
                .expected
                .as_i64()
                .filter(|tx| *tx > 0)
                .ok_or_else(|| {
                    quipu::Error::InvalidValue("expected positive fact_tx or absent".into())
                })?,
        )
    };
    write_blocking(move || {
        let value = match &input.value {
            Value::Null => None,
            Value::String(s) => Some(s.as_str()),
            _ => {
                return Err(
                    quipu::Error::InvalidValue("expected literal string or null".into()).into(),
                );
            }
        };
        let tx = grant.compare_and_set(
            &mut store.lock(),
            &input.subject,
            &input.predicate,
            expected,
            value,
            &principal.iri,
        )?;
        Ok(Json(json!({"fact_tx":tx})))
    })
    .await
}

#[cfg(test)]
#[path = "predicate_cas_tests.rs"]
mod tests;
