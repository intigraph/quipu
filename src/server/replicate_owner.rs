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

/// One request's authority over the graphs of one routed owner. The stream and
/// the first copy (`asof_owner.rs`) admit and recheck through this same type.
pub(crate) struct Owner {
    serving: Arc<Serving>,
    pin: Coordinate,
    /// The canonical graph of the owner that holds every selected graph.
    canonical: String,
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

fn authorize(
    serving: &Serving,
    access: &Access,
    central: Option<&(axum::http::HeaderMap, quipu::transaction_auth::Identity)>,
) -> quipu::Result<()> {
    if !access.check() {
        return Err(denied());
    }
    if let Some((headers, identity)) = central {
        composed::current(serving, headers, identity)?;
    }
    Ok(())
}

/// Who is asking, taken from the request before its work leaves the request's
/// task.
pub(crate) struct Caller {
    scoped: bool,
    headers: axum::http::HeaderMap,
    identity: Option<quipu::transaction_auth::Identity>,
}

impl Caller {
    pub(crate) fn current(headers: axum::http::HeaderMap) -> Self {
        Self {
            scoped: crate::auth::replication_access::Scope::current().is_scoped(),
            headers,
            identity: crate::auth::request_identity(),
        }
    }

    /// The credential and identity every later check must still match. A
    /// scoped caller has none: its [`Access`] is its authority.
    fn central(
        self,
        serving: &Serving,
    ) -> quipu::Result<Option<(axum::http::HeaderMap, quipu::transaction_auth::Identity)>> {
        if self.scoped {
            return Ok(None);
        }
        let identity = match self.identity {
            Some(identity) => composed::current(serving, &self.headers, &identity)?,
            None => composed::authenticate(serving, &self.headers)?,
        };
        let mut credential = axum::http::HeaderMap::new();
        credential.insert(
            axum::http::header::AUTHORIZATION,
            self.headers[axum::http::header::AUTHORIZATION].clone(),
        );
        Ok(Some((credential, identity)))
    }
}

impl Owner {
    /// Admit `caller` to `graphs`, which must all belong to one routed owner.
    /// Without a `pin` the request starts at that owner's current route.
    pub(crate) fn admit(
        serving: Arc<Serving>,
        caller: Caller,
        access: Access,
        graphs: Vec<String>,
        pin: Option<Coordinate>,
    ) -> quipu::Result<Self> {
        let central = caller.central(&serving)?;
        // Authority first: a refused caller learns nothing about placement.
        authorize(&serving, &access, central.as_ref())?;
        let names = graphs.iter().map(String::as_str).collect::<Vec<_>>();
        let plans = serving.dataset.catalog().plan_read(&names);
        let route = match plans.as_deref() {
            Ok([plan]) if plan.owner.graph != quipu::schema::ROOT_GRAPH_IRI => plan.owner,
            _ => {
                return Err(quipu::Error::InvalidValue(
                    "replication requires one routed owner".into(),
                ));
            }
        };
        let pin = pin.unwrap_or_else(|| Coordinate::start(route));
        history::validate(&pin, &[route])?;
        let canonical = route.graph.clone();
        Ok(Self {
            serving,
            pin,
            canonical,
            graphs,
            access,
            central,
            gate: Mutex::new(()),
        })
    }

    pub(crate) fn pin(&self) -> &Coordinate {
        &self.pin
    }

    pub(crate) fn authorize(&self) -> quipu::Result<()> {
        authorize(&self.serving, &self.access, self.central.as_ref())
    }

    fn reserve(&self) -> quipu::Result<quipu::read_authorization::ComposedReadPermit> {
        self.serving
            .admission
            .try_reserve()
            .map_err(|_| quipu::Error::ReadAdmissionShed {
                waited_ms: 0,
                class: "replication",
                reason: "owner reader busy",
                retry_after_s: 1,
            })
    }

    /// Take the first copy from one published cut, then pin this request to
    /// that cut and check everything again. The composed-read permit is held
    /// for the whole read phase: it accounts for the cut's own connection. The
    /// owner's pooled readers stay free. A refused recheck leaves no spool.
    pub(crate) fn copy(
        mut self,
        request: &quipu::asof_share::Request,
        spool: &std::path::Path,
        limits: &quipu::asof_share::Limits,
    ) -> quipu::Result<Result<(Self, quipu::asof_share::Cut), CutError>> {
        self.authorize()?;
        // Before the snapshot, so that listing the spool never pins the WAL.
        let spool = match quipu::asof_share::OwnerSpool::open(spool, limits) {
            Ok(spool) => spool,
            Err(error) => return Ok(Err(error)),
        };
        let permit = self.reserve()?;
        let dataset = &self.serving.dataset;
        dataset.verify_replication_fence()?;
        let names = self.graphs.iter().map(String::as_str).collect::<Vec<_>>();
        let snapshot = dataset.snapshot_published(
            &names,
            Instant::now() + self.serving.timeout,
            self.serving.admission.allocation(),
        )?;
        let cut = quipu::asof_share::cut_owner(snapshot, request, &spool, limits);
        drop(permit);
        let cut = match cut {
            Ok(cut) => cut,
            Err(error) => return Ok(Err(error)),
        };
        self.pin.local_tx = cut.manifest.watermark_tx;
        #[cfg(test)]
        if let Some(barrier) = &self.serving.before_recheck {
            barrier();
        }
        if let Err(error) = self.confirm() {
            let _ = std::fs::remove_file(&cut.spool);
            return Err(error);
        }
        Ok(Ok((self, cut)))
    }

    /// Check the grant, route, generation and epoch now, against a new capture
    /// of the owner. Waits up to the central read timeout for a busy reader,
    /// and never for a refusal.
    pub(crate) fn confirm(&self) -> quipu::Result<()> {
        let deadline = Instant::now() + self.serving.timeout;
        loop {
            let result = self.read(|_| Ok(()));
            let busy = result.as_ref().err().is_some_and(|error| {
                matches!(error, quipu::Error::ReadAdmissionShed { .. })
                    || quipu::error::capture_contention::is_transient(error)
            });
            if !busy || Instant::now() >= deadline {
                return result;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn read<T>(
        &self,
        work: impl FnOnce(&CapturedRead<'_>) -> quipu::Result<T>,
    ) -> quipu::Result<T> {
        let _guard = self.gate.lock().map_err(|_| denied())?;
        self.authorize()?;
        let deadline = Instant::now() + self.serving.timeout;
        let _permit = self.reserve()?;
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
        let message = "owner first copy unavailable here: request it from /share/asof with \"owner_cut\": true, then resume with its owner_cursor";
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
    let caller = Caller::current(headers);
    let opened = {
        let store = store.clone();
        let id = id.clone();
        let access = access.clone();
        crate::admission::read_blocking(move || {
            let graphs = scope.into_iter().chain(context).collect();
            let owner = Arc::new(Owner::admit(serving, caller, access, graphs, Some(pin))?);
            let hints = owner
                .serving
                .dataset
                .publication_hints(&owner.canonical)
                .ok_or_else(|| {
                    quipu::Error::InvalidValue("replication requires one routed owner".into())
                })?;
            let identity =
                store.writer.lock().signing_identity().ok_or_else(|| {
                    quipu::Error::CannotVerify("stream signing unavailable".into())
                })?;
            let request = StreamRequest {
                graphs: request.graphs,
                context_graphs: request.context_graphs,
                since: owner.pin.local_tx,
                expected_log_epoch: Some(owner.pin.log_epoch.clone()),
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
