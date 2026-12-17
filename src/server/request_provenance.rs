tokio::task_local! {
    /// The declared write provenance of this request, set on
    /// write routes only.
    pub(super) static REQUEST_WRITE_PROVENANCE: Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>>;
}

/// The request's write provenance, to carry across a `spawn_blocking` hop.
pub(crate) fn request_write_provenance()
-> Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>> {
    REQUEST_WRITE_PROVENANCE
        .try_with(Clone::clone)
        .ok()
        .flatten()
}

/// Run `fut` with this request's write provenance credited with a VERIFIED
/// attestation identity. Call only after the attestation has
/// verified. A request with no write provenance (not a write route) is left as
/// it is.
pub(crate) async fn with_verified_write_identity<F: std::future::Future>(fut: F) -> F::Output {
    let credited =
        request_write_provenance().map(|p| std::sync::Arc::new(p.with_verified_identity()));
    REQUEST_WRITE_PROVENANCE.scope(credited, fut).await
}

/// Classify the request's provenance headers, for a write route only.
pub(super) fn write_provenance_of(
    headers: &axum::http::HeaderMap,
    client: &str,
    endpoint: &str,
) -> Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>> {
    quipu::write_kind::WriteKind::for_route(endpoint)?;
    let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    Some(std::sync::Arc::new(
        quipu::write_provenance::RequestProvenance::classify(
            client,
            endpoint,
            [
                value("x-quipu-agent"),
                value("x-quipu-harness"),
                value("x-quipu-host"),
                value("x-quipu-session"),
                value("x-quipu-model"),
            ],
        ),
    ))
}
