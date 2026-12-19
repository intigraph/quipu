//! Signed HTTP writes: a write authenticated by a session attestation instead
//! of a bearer (aegis-bys8d1).
//!
//! The client signs `session_attestation::canonical_message` over the request's
//! method, path, content type and body hash with a key registered once, out of
//! band, through `quipu attest`. Nothing secret crosses the wire.
//!
//! Signed reads settle BEFORE handler dispatch, so only one concurrent copy can
//! observe the read result. They spend into a ledger file of their own and
//! re-read the binding on the verifier connection, so they never wait for the
//! graph writer; without that file they settle under the writer lock. Signed writes have three
//! stages, each for a reason stated where it happens:
//! 1. HERE, before the handler: decode the envelope, hash the body, and run every
//!    check except the nonce spend against a READ connection, plus a read of
//!    whether the nonce is already spent. A cheap, early refusal.
//! 2. When the handler takes the writer lock (`StoreHandle::lock`): the binding
//!    is re-checked and the nonce spent in the same lock hold as the work, and a
//!    refused request cannot open a transaction (`transaction_auth::record`).
//! 3. HERE, after the handler: the refusal, if any, becomes a 401 with its
//!    verdict; otherwise the nonce is spent durably (a spend inside a savepoint
//!    that rolled back must not leave it replayable, and a write that took no
//!    writer lock must not be replayable later against a different state).
//!
//! An attestation header that is present but invalid is a 401. It NEVER falls
//! back to a bearer on the same request.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use quipu::session_attestation::{AttestationEnvelope, Refusal};
use quipu::transaction_auth::{AttestState, AttestationSlot, Identity, PendingAttestation};
use quipu::verified_write::{ATTESTED_PATHS, MAX_SIGNED_BODY as MAX_BODY, SignedRequest};

use crate::SharedStore;
use crate::auth_phase::{Observation, Phase};

/// The header carrying `base64url(JSON AttestationEnvelope)`, unpadded.
pub(crate) const HEADER: &str = "x-quipu-attestation";

pub(crate) async fn handle(
    store: SharedStore,
    keys_required: bool,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let observation = req.extensions().get::<Observation>().cloned();
    if let Some(trace) = &observation {
        trace.start(Phase::Verify);
    }
    let (pending, identity, req) = match verify(&store, keys_required, req).await {
        Ok(verified) => verified,
        Err(refusal) => {
            if let Some(trace) = &observation {
                trace.finish(Phase::Verify);
            }
            return refuse(&refusal);
        }
    };
    // Only reads have already committed their nonce in verify. Capture this
    // before dispatch: a write may become Spent inside a rolled-back savepoint.
    let settled_read = pending.state() == AttestState::Spent;
    let mut req = req;
    req.extensions_mut()
        .insert(quipu::http_auth::AuthenticatedPrincipal::attested(
            &identity.principal,
        ));
    // The verified binding names the writer, so the write is counted with that
    // agent and session even though a signed client omits those headers
    // (aegis-7zp4rc.2).
    if let Some(trace) = &observation {
        trace.start(Phase::Handler);
    }
    let mut response = crate::request_middleware::with_verified_write_identity(
        super::run_identified(Some(identity), next.run(req)),
    )
    .await;
    if let Some(trace) = &observation {
        trace.finish(Phase::Handler);
    }
    if let AttestState::Refused { verdict, message } = pending.state() {
        return refuse(&Refusal { verdict, message });
    }
    // Spent by the lock hook = spent in autocommit at lock acquisition, so
    // already durable: a failure here is benign. UNSPENT = no writer lock was
    // taken, so nothing was mutated; if the spend fails, the nonce would stay
    // replayable against a later state, so answer INDETERMINATE (503) rather
    // than 2xx. That loses nothing and a client re-signs (malcolm, bys8d1).
    let was_unspent = pending.state() == AttestState::Unspent;
    if !settled_read && let Err(e) = spend_durably(&store, &pending, observation).await {
        eprintln!(
            "{} signed write: durable nonce spend failed for session {}: {e}",
            quipu::time::now_iso(),
            pending.session
        );
        if was_unspent {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "error": "signed write indeterminate: its nonce could not be recorded; \
                              nothing was written; re-sign with a fresh nonce",
                    "verdict": "error",
                    "indeterminate": true,
                })),
            )
                .into_response();
        }
    }
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthOutcome::AuthenticatedAttested);
    response
}

type Verified = (Arc<PendingAttestation>, Identity, axum::extract::Request);

async fn verify(
    store: &SharedStore,
    keys_required: bool,
    req: axum::extract::Request,
) -> Result<Verified, Refusal> {
    let observation = req.extensions().get::<Observation>().cloned();
    let invalid = |message: &str| Refusal {
        verdict: "invalid",
        message: message.to_owned(),
    };
    let path = req.uri().path().to_owned();
    if req.uri().query().is_some() {
        return Err(invalid("a signed write must not carry a query string"));
    }
    let matched = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or(path.as_str(), axum::extract::MatchedPath::as_str);
    let read_route = !quipu::http_auth::is_write_request(&path, req.method().as_str())
        && quipu::http_auth::READ_ENDPOINTS.contains(&matched);
    if !ATTESTED_PATHS.contains(&path.as_str()) && !read_route {
        return Err(invalid(&format!(
            "signed writes are accepted on {} only",
            ATTESTED_PATHS.join(", ")
        )));
    }
    let envelope = decode(
        req.headers()
            .get(HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
    )?;
    let claimed_agent = req
        .headers()
        .get("X-Quipu-Agent")
        .map(|v| v.to_str().map(str::to_owned))
        .transpose()
        .map_err(|_| invalid("invalid declared agent header"))?;
    let claimed_session = req
        .headers()
        .get("X-Quipu-Session")
        .map(|v| v.to_str().map(str::to_owned))
        .transpose()
        .map_err(|_| invalid("invalid declared session header"))?;
    let method = req.method().as_str().to_owned();
    let content_type = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| invalid("the request body could not be read within the size limit"))?;

    // The one canonical check of these exact bytes, shared with in-process
    // callers (quipu::verified_write), run against a READ connection.
    let checked = {
        let store = store.clone();
        let envelope = envelope.clone();
        let (method, path, content_type) = (method.clone(), path.clone(), content_type.clone());
        let bytes = bytes.clone();
        crate::base::spawn_tracked(move || {
            // Only local binding, audience and nonce tables are consulted.
            // A graph query can hold an ordinary reader for its entire scan.
            let reader = match &store.verifier {
                Some(verifier) => verifier.lock(),
                None => store.read(),
            };
            let request = SignedRequest {
                method: &method,
                path: &path,
                content_type: &content_type,
                body: &bytes,
            };
            quipu::verified_write::check_signed_request(
                &reader,
                &envelope,
                request,
                quipu::time::epoch_secs(),
            )
            .map(|(principal, _)| principal)
        })
        .await
        .map_err(|e| Refusal {
            verdict: "error",
            message: format!("attestation check failed: {e}"),
        })??
    };

    // X-Quipu-Agent / X-Quipu-Session are DECLARED provenance, not identity:
    // sd sends the crew agent and the harness session on every request, and
    // they never equal a per-host key binding. Comparing them with enforcement
    // off refused every sd signed write in production (aegis-m6o, 2026-10-21),
    // so the comparison is an enforcement-on check only.
    if keys_required
        && (claimed_agent.as_ref().is_some_and(|v| v != &checked.agent)
            || claimed_session
                .as_ref()
                .is_some_and(|v| v != &checked.session))
    {
        return Err(invalid(
            "declared identity differs from the authenticated session",
        ));
    }
    let pending = PendingAttestation::new(
        checked.session.clone(),
        envelope.nonce.clone(),
        checked.key_id.clone(),
        checked.introducer.clone(),
    );
    if let Some(trace) = &observation {
        trace.finish(Phase::Verify);
    }
    if read_route {
        // Reads never enter the writer barrier in their handler. Settle before
        // dispatch, using the existing atomic binding re-check and nonce spend.
        // A post-handler INSERT OR IGNORE cannot exclude concurrent readers.
        let (store, pending) = (store.clone(), pending.clone());
        if let Some(trace) = &observation {
            trace.start(Phase::PreDispatch);
        }
        tokio::task::spawn_blocking(move || {
            if let Some(trace) = &observation {
                trace.transition(Phase::PreDispatch, Phase::PreWait);
            }
            let held = || {
                if let Some(trace) = &observation {
                    trace.transition(Phase::PreWait, Phase::PreHeld);
                }
            };
            // With its own ledger a read never queues behind a graph write
            // transaction; the verifier re-reads the binding in autocommit.
            let result = match (&store.verifier, &store.read_nonces) {
                (Some(verifier), Some(ledger)) => {
                    let reader = verifier.lock();
                    held();
                    let checked = reader.recheck_read_binding(&pending);
                    // Release the shared verifier before the ledger's commit sync.
                    drop(reader);
                    checked.and_then(|()| ledger.settle(&pending))
                }
                _ => store.lock_observed(held).settle_read_attestation(&pending),
            };
            if let Some(trace) = &observation {
                trace.finish(Phase::PreHeld);
            }
            match pending.state() {
                AttestState::Refused { verdict, message } => Err(Refusal { verdict, message }),
                _ => result.map_err(|e| Refusal {
                    verdict: "error",
                    message: e.to_string(),
                }),
            }
        })
        .await
        .map_err(|e| Refusal {
            verdict: "error",
            message: format!("signed read admission failed: {e}"),
        })??;
    }
    let identity = Identity {
        principal: checked.agent.clone(),
        credential_id: Some(checked.key_id.clone()),
        auth_class: "attested_session".to_owned(),
        attestation: AttestationSlot(Some(pending.clone())),
    };
    let req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
    Ok((pending, identity, req))
}

/// `base64url(JSON AttestationEnvelope)`, with or without padding.
fn decode(header: &str) -> Result<AttestationEnvelope, Refusal> {
    let invalid = |message: String| Refusal {
        verdict: "invalid",
        message,
    };
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(header.trim().trim_end_matches('='))
        .map_err(|e| invalid(format!("{HEADER} is not base64url: {e}")))?;
    serde_json::from_slice(&raw)
        .map_err(|e| invalid(format!("{HEADER} is not an attestation envelope: {e}")))
}

async fn spend_durably(
    store: &SharedStore,
    pending: &PendingAttestation,
    observation: Option<Observation>,
) -> quipu::Result<bool> {
    let store = store.clone();
    let (session, nonce) = (pending.session.clone(), pending.nonce.clone());
    if let Some(trace) = &observation {
        trace.start(Phase::PostDispatch);
    }
    crate::base::spawn_tracked(move || {
        if let Some(trace) = &observation {
            trace.transition(Phase::PostDispatch, Phase::PostWait);
        }
        let guard = store.lock_observed(|| {
            if let Some(trace) = &observation {
                trace.transition(Phase::PostWait, Phase::PostHeld);
            }
        });
        let result = guard.attestation_ensure_spent(&session, &nonce);
        drop(guard);
        if let Some(trace) = &observation {
            trace.finish(Phase::PostHeld);
        }
        result
    })
    .await
    .map_err(|e| quipu::Error::InvalidValue(format!("durable nonce spend failed: {e}")))?
}

fn refuse(refusal: &Refusal) -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({
            "error": format!("unauthorized: signed write refused ({})", refusal.verdict),
            "verdict": refusal.verdict,
            "message": refusal.message,
            "reason": "attestation_refused",
            "credential_type": "attested_signature",
            "expected_scope": "write",
            "provisioning": "Ask the identity introducer to register the client public key and bind its agent/session with allow_write; renew expired bindings. A rejected signature never falls back to bearer authentication.",
        })),
    )
        .into_response();
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthOutcome::Unauthorized);
    response
}

#[cfg(test)]
#[path = "write_attest_tests.rs"]
mod tests;
