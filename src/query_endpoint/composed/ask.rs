//! Resolve names on the registry connection, then release it before capture.
use super::*;
use quipu::mcp::named_query::split::NamedRead;

enum Answer {
    Local(JsonValue),
    Routed(NamedRead),
}

/// Answer one `/ask` body. It reads only the declared `quipu_ask` fields. The
/// schema audit resolves calls by bare function name, so this must not share the
/// name of the `/query` path's `answer`, which reads that tool's fields.
pub(crate) async fn answer_named_query(
    state: SharedStore,
    mut headers: HeaderMap,
    input: JsonValue,
) -> Result<axum::response::Response, AppError> {
    let serving = state.central_reads.get().cloned();
    if state.relay.is_some() {
        return Ok(crate::relay::outside());
    }
    let request = input.clone();
    let answer = crate::admission::read_blocking(move || {
        let (catalog, limit) = match state.central_reads.get() {
            Some(s) => (s.dataset.catalog(), s.dataset.attach_limit()),
            None => (
                state.local_catalog.get().ok_or_else(denied)?.as_ref(),
                usize::MAX,
            ),
        };
        let store = state.read();
        store.query_snapshot(|_| -> Result<_, AppError> {
            if let Some(read) = NamedRead::plan(&store, &request, catalog, limit)? {
                return Ok(Answer::Routed(read));
            }
            Ok(Answer::Local(crate::input_fields::annotate(
                "quipu::tool_ask",
                &request,
                quipu::tool_ask(&store, &request)?,
            )))
        })?
    })
    .await?;
    let read = match answer {
        Answer::Local(value) => return Ok(axum::Json(value).into_response()),
        Answer::Routed(read) => read,
    };
    let Some(serving) = serving else {
        return Ok(crate::protection::incomplete(&format!(
            "named query '{}' requires central reads for its graph owners",
            input["name"].as_str().unwrap_or_default()
        )));
    };
    // /ask always returns named-query JSON, irrespective of Accept.
    headers.remove(header::ACCEPT);
    let (text, graphs) = read.selection();
    let query = json!({"query": text});
    let observation = crate::query_usage::Observation::new(
        &query,
        crate::request_middleware::request_id(),
        serving.auth.log_query_admission,
        &headers,
    );
    answer_observed(
        serving,
        headers,
        query,
        graphs.clone(),
        observation,
        Some((read, input)),
    )
    .await
}
