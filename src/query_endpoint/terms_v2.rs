//! HTTP framing for the explicit strict representation, never a legacy fallback.
use super::*;

pub(super) fn validate_request(headers: &HeaderMap, input: &JsonValue) -> Result<(), AppError> {
    if headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(quipu::rdf_terms_v2::accepts)
        && (input.get("federated").and_then(JsonValue::as_bool) == Some(true)
            || input.get("tx").is_some_and(JsonValue::is_object))
    {
        return Err(quipu::rdf_terms_v2::refusal("unsupported-kind").into());
    }
    Ok(())
}

pub(super) fn response(
    store: &quipu::Store,
    input: &JsonValue,
    result: &quipu::QueryResult,
    truncated: bool,
    shape: quipu::request_usage::QueryShape,
) -> Result<axum::response::Response, AppError> {
    let body = quipu::rdf_terms_v2::serialize_bounded(
        store,
        result,
        truncated,
        quipu::rdf_terms_v2::MAX_RESPONSE_BYTES,
    )?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        quipu::rdf_terms_v2::MEDIA_TYPE.parse().unwrap(),
    );
    headers.insert("x-quipu-truncated", "false".parse().unwrap());
    super::super::input_fields::query_header(input, &mut headers);
    if let Some(inference) = quipu::inference_header(&quipu::query_inference(store, input)?) {
        headers.insert(
            "x-quipu-inference",
            inference
                .parse()
                .map_err(|_| quipu::rdf_terms_v2::refusal("invalid-inference"))?,
        );
    }
    Ok(super::super::query_usage::annotate(
        (headers, body).into_response(),
        shape,
        super::super::query_usage::result_size(result),
    ))
}
