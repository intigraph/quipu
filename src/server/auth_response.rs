//! Credential provisioning metadata for definite bearer refusals.
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// Where the server accepts a signed request, for the bearer refusal below.
/// The write routes come from the list the verifier enforces, so the text cannot
/// name a different set. Reads need the same write-scoped binding as writes.
fn signed_authentication() -> String {
    format!(
        "Signed authentication is accepted on read endpoints and, for writes, only on {}. For \
         reads and writes it requires a registered, unexpired identity with write scope.",
        quipu::verified_write::ATTESTED_PATHS.join(", ")
    )
}

pub(super) fn unauthorized(path: &str, why: &str) -> Response {
    (
                                StatusCode::UNAUTHORIZED,
                                axum::Json(serde_json::json!({
                                    "error": format!(
                                        "unauthorized: {path} is an authentication-gated endpoint and requires a bearer \
                                         token. Send `Authorization: Bearer <token>`. Read endpoints \
                                         (/query, /search, entity reads, /health) are open and need no \
                                         credential.{why}"
                                    ),
                                    "endpoint": path,
                                    "reason": "missing_or_invalid_bearer_token",
                                    "credential_type": "bearer",
                                    "provisioning": format!(
                                        "Obtain an accepted token from this server's administrator. Clients that follow the Quipu token convention read ~/.config/quipu/token (mode 0400), overridden by QUIPU_AUTH_TOKEN_FILE or QUIPU_AUTH_TOKEN. Configure a matching token; installing an arbitrary token cannot grant access. {} See the REST API reference Authentication section for provisioning.",
                                        signed_authentication(),
                                    ),
                                })),
                            )
                                .into_response()
}

/// The 401 body for a server whose reads require this store's credential too
/// (`read_auth = "bearer"`): it must not tell the caller that reads are open.
pub(super) fn unauthorized_private(path: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({
            "error": format!(
                "unauthorized: {path} requires this store's bearer token. This server requires a \
                 credential for reads as well as writes (read_auth = \"bearer\"); only the \
                 configured liveness paths are open. Send `Authorization: Bearer <token>`."
            ),
            "endpoint": path,
            "reason": "missing_or_invalid_bearer_token",
            "credential_type": "bearer",
            "provisioning": "Obtain an accepted token from this server's administrator. See the REST API reference Authentication section.",
        })),
    )
        .into_response()
}
