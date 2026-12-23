//! `POST /share/asof` with `owner_cut`: the first copy for a reader of one
//! routed graph-set owner. The owner stream (`replicate_owner.rs`) continues it.
//!
//! The copy uses the share's own read phase, ceilings, spool and frames, and
//! the owner stream's admission. The signed manifest names the owner's store,
//! epoch and published transaction, which are the reader's `owner_cursor`.

use std::sync::Arc;

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use quipu::asof_share::{Limits, Request};
use serde_json::json;

use super::super::replicate_stream::owner::Caller;
pub(super) use super::super::replicate_stream::owner::Owner;
use super::{Release, read_phase, refusal, spool_dir, stream_cut, sweep_expired, unavailable};
use crate::{
    SharedStore, auth::replication_access::Access, base::AppError, feed_stream::stream_slot,
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerRequest {
    graphs: Vec<String>,
    #[serde(default)]
    context_graphs: Vec<String>,
    owner_cut: bool,
    #[serde(default)]
    destination: quipu::share_scrub::ShareDestination,
}

/// Whether a request body names `owner_cut`. A body that does not parse is not
/// one: the store request then reports what is wrong with it.
pub(super) fn selected(body: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    struct Kind {
        owner_cut: Option<serde::de::IgnoredAny>,
    }
    serde_json::from_slice::<Kind>(body).is_ok_and(|kind| kind.owner_cut.is_some())
}

/// Whether a frame may leave now. Every frame needs the live grant. The frame
/// that completes the copy also needs the unchanged route, generation and
/// epoch: without it the reader holds nothing it may apply.
pub(super) async fn releases(owner: &Arc<Owner>, last: bool) -> bool {
    let owner = owner.clone();
    crate::base::blocking(move || {
        Ok(if last {
            owner.confirm()
        } else {
            owner.authorize()
        }
        .is_ok())
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn share(
    store: SharedStore,
    headers: axum::http::HeaderMap,
    request: OwnerRequest,
) -> Response {
    let Some(access) = Access::admit(&request.graphs, &request.context_graphs).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if store.relay.is_some() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !request.owner_cut {
        return AppError::from(quipu::Error::InvalidValue(
            "owner_cut must be true, or absent for a cut of this store".into(),
        ))
        .into_response();
    }
    let Some(serving) = store.central_reads.get().cloned() else {
        return unavailable("owner copy requires graph-set central reads", &json!({}));
    };
    let (scope, context) =
        match quipu::asof_share::scope_lists(&request.graphs, &request.context_graphs) {
            Ok(lists) => lists,
            Err(error) => return refusal(error),
        };
    let Some(slot) = stream_slot() else {
        return unavailable("stream_capacity_exhausted", &json!({}));
    };
    let phase = match read_phase() {
        Ok(phase) => phase,
        Err(refusal) => return refusal,
    };
    let caller = Caller::current(headers);
    let dir = spool_dir();
    let copied = {
        let access = access.clone();
        crate::admission::read_blocking(move || {
            let _phase = phase;
            let graphs = scope.into_iter().chain(context).collect();
            let owner = Owner::admit(serving, caller, access, graphs, None)?;
            // A copy without a stream to continue it is of no use, so a
            // source that cannot sign one refuses before it reads.
            let identity =
                store.writer.lock().signing_identity().ok_or_else(|| {
                    quipu::Error::CannotVerify("stream signing unavailable".into())
                })?;
            sweep_expired(&dir);
            let request = Request {
                graphs: request.graphs,
                context_graphs: request.context_graphs,
                tx: None,
                expected_store_id: owner.pin().store_id.clone(),
                destination: request.destination,
            };
            Ok(match owner.copy(&request, &dir, &Limits::default())? {
                Ok((owner, cut)) => {
                    let signature = quipu::asof_share::sign_manifest(&cut.manifest, &identity)?;
                    Ok((owner, cut, signature))
                }
                Err(error) => Err(error),
            })
        })
        .await
    };
    let (owner, cut, signature) = match copied {
        Ok(Ok(copied)) => copied,
        Ok(Err(error)) => return refusal(error),
        Err(error) => return error.into_response(),
    };
    let release = Release {
        access,
        owner: Some(Arc::new(owner)),
    };
    stream_cut(cut, slot, Some(&signature), release)
}
