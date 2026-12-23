//! Owner coordinates are accepted only on the graph-set publication path.
use super::*;
use crate::query_endpoint::composed::{
    self, Serving,
    history::{self, Coordinate},
};
use quipu::store::graph_owner::CapturedRead;
use std::sync::Arc;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerRequest {
    graphs: Vec<String>,
    #[serde(default)]
    context_graphs: Vec<String>,
    owner_cursor: Option<Coordinate>,
}

pub(super) struct Owner {
    serving: Arc<Serving>,
    pin: Coordinate,
    graphs: Vec<String>,
    access: Access,
    central: Option<(axum::http::HeaderMap, quipu::transaction_auth::Identity)>,
    // Serialize producer, output and challenge checks for this session. A
    // single-reader owner must not contend with itself.
    gate: Mutex<()>,
}

fn denied() -> quipu::Error {
    quipu::Error::PolicyDenied("owner replication denied".into())
}

impl Owner {
    fn authorize(&self) -> quipu::Result<()> {
        if !self.access.check() {
            return Err(denied());
        }
        if let Some((headers, identity)) = &self.central {
            composed::current(&self.serving, headers, identity)?;
        }
        Ok(())
    }

    fn read<T>(
        &self,
        work: impl FnOnce(&CapturedRead<'_>) -> quipu::Result<T>,
    ) -> quipu::Result<T> {
        let _guard = self.gate.lock().map_err(|_| denied())?;
        self.authorize()?;
        let deadline = Instant::now() + self.serving.timeout;
        let _permit =
            self.serving
                .admission
                .try_reserve()
                .map_err(|_| quipu::Error::ReadAdmissionShed {
                    waited_ms: 0,
                    class: "replication",
                    reason: "owner reader busy",
                    retry_after_s: 1,
                })?;
        let dataset = &self.serving.dataset;
        let names = self.graphs.iter().map(String::as_str).collect::<Vec<_>>();
        dataset.verify_replication_fence()?;
        let result = dataset.read_published(&names, deadline, |read| {
            history::validate(&self.pin, &[read.route])?;
            history::check_head(&self.pin, read)?;
            work(read)
        })?;
        self.authorize()?;
        Ok(result)
    }

    pub(super) async fn ended(
        self: &Arc<Self>,
        boundary: Boundary,
    ) -> Result<Option<&'static str>, AppError> {
        let owner = self.clone();
        crate::admission::read_blocking(move || {
            Ok(owner
                .read(|read| boundary.ended_reason(read.store))
                .unwrap_or(Some("owner replication boundary unavailable")))
        })
        .await
    }
}

pub(super) async fn open(
    store: SharedStore,
    headers: axum::http::HeaderMap,
    request: OwnerRequest,
) -> Response {
    let scoped = crate::auth::replication_access::Scope::current().is_scoped();
    let Some(access) = Access::admit(&request.graphs, &request.context_graphs).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if store.relay.is_some() || headers.contains_key("x-quipu-shapes") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(serving) = store.central_reads.get().cloned() else {
        return unavailable("owner replication requires graph-set central reads");
    };
    let Some(pin) = request.owner_cursor else {
        let message = "owner first copy unavailable: resume requires an owner_cursor from a consistent copy of this scope";
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error":message})),
        )
            .into_response();
    };
    let Ok((scope, context)) =
        quipu::asof_share::scope_lists(&request.graphs, &request.context_graphs)
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(slot) = stream_slot() else {
        return unavailable("stream_capacity_exhausted");
    };
    let Some(id) = session_id() else {
        return unavailable("stream_session_unavailable");
    };
    let original = crate::auth::request_identity();
    let opened = {
        let store = store.clone();
        let id = id.clone();
        let access = access.clone();
        crate::admission::read_blocking(move || {
            let central = if scoped {
                None
            } else {
                let original = match original {
                    Some(identity) => composed::current(&serving, &headers, &identity)?,
                    None => composed::authenticate(&serving, &headers)?,
                };
                let mut credential = axum::http::HeaderMap::new();
                credential.insert(
                    axum::http::header::AUTHORIZATION,
                    headers[axum::http::header::AUTHORIZATION].clone(),
                );
                Some((credential, original))
            };
            let owner = Arc::new(Owner {
                serving,
                pin,
                graphs: scope.into_iter().chain(context).collect(),
                access,
                central,
                gate: Mutex::new(()),
            });
            owner.authorize()?;
            let dataset = &owner.serving.dataset;
            let names = owner.graphs.iter().map(String::as_str).collect::<Vec<_>>();
            let invalid =
                || quipu::Error::InvalidValue("replication requires one routed owner".into());
            let plans = dataset.catalog().plan_read(&names).map_err(|_| invalid())?;
            let [plan] = plans.as_slice() else {
                return Err(invalid().into());
            };
            history::validate(&owner.pin, &[plan.owner])?;
            let hints = dataset
                .publication_hints(&plan.owner.graph)
                .ok_or_else(invalid)?;
            let identity =
                store.writer.lock().signing_identity().ok_or_else(|| {
                    quipu::Error::CannotVerify("stream signing unavailable".into())
                })?;
            let request = StreamRequest {
                graphs: request.graphs,
                context_graphs: request.context_graphs,
                since: owner.pin.local_tx,
                expected_store_id: owner.pin.store_id.clone(),
            };
            let opened =
                owner.read(|read| Ok(Session::open(read.store, &request, id, identity)))?;
            Ok((owner, hints, opened))
        })
        .await
    };
    let (owner, hints, opened) = match opened {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let (session, first) = match opened {
        Ok(v) => v,
        Err(CutError::Refused(e)) => return AppError::from(e).into_response(),
        Err(CutError::Aborted(_)) => return unavailable("owner stream aborted"),
    };
    start(
        store,
        session,
        first,
        access,
        slot,
        false,
        Some((owner, hints)),
    )
    .await
}

pub(super) async fn produce(
    owner: Arc<Owner>,
    mut session: Session,
    frames: mpsc::Sender<Frame>,
    mut inbox: mpsc::Receiver<Challenge>,
    mut hints: tokio::sync::watch::Receiver<()>,
) {
    let mut nonce = None;
    let mut heartbeat = false;
    loop {
        let owner = owner.clone();
        let poll = crate::admission::read_blocking(move || {
            let (page, caught_up) = owner.read(|read| {
                let page = session.poll_owner(read, POLL_TXS, nonce)?;
                Ok((page, session.covered_through(read.published_tx)))
            })?;
            Ok((session, page, caught_up))
        })
        .await;
        let Ok((returned, (mut batch, answered), caught_up)) = poll else {
            return;
        };
        session = returned;
        if answered {
            nonce = None;
        }
        let sent = !batch.is_empty();
        if heartbeat && !sent {
            batch.push(session.heartbeat());
        }
        heartbeat = false;
        for frame in batch {
            if frames.send(frame).await.is_err() {
                return;
            }
        }
        if session.ended() {
            return;
        }
        // Hints were subscribed before opening. Once caught up, an extra
        // empty poll would needlessly compete with a reconnect for admission.
        if !caught_up || nonce.is_some() {
            continue;
        }
        tokio::select! {
            changed=hints.changed()=> if changed.is_err(){return},
            challenge=inbox.recv()=> match challenge {
                Some((value,_,_))=>nonce=Some(value),
                None=>return,
            },
            ()=frames.closed()=>return,
            ()=tokio::time::sleep(HEARTBEAT)=>heartbeat=true,
        }
    }
}
