//! `POST /replicate/stream` and `POST /replicate/challenge`: the scoped
//! replication stream (docs/design/local-sync-mode.md §5) over SSE.
//!
//! The request names graphs and context graphs, with either a legacy
//! `expected_store_id` and `since`, or an explicit `owner_cursor`.
//! It is a POST for the same reason as `/share/asof`: graph IRIs are arbitrary
//! and do not belong in a query string.
//!
//! Each session runs one producer task. It polls the store's change log in
//! the session's scope (`quipu::replicate_source::Session`) whenever a commit
//! is hinted, a challenge arrives or a heartbeat is due, and hands frames to
//! the response through a bounded channel. A client that goes away closes the
//! channel, which ends the task and unregisters the session.
//!
//! A challenge is delivered to its session's task, which answers it from a
//! read made after receipt (`Session::poll`). Scoped sessions also require the opening
//! credential and a live grant for every graph.

use super::replicate_challenge_timing::{self as timing, Stage};
use crate::auth::replication_access::Access;
use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use std::time::Instant;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response, Sse, sse::Event},
};
use futures::stream::unfold;
use quipu::asof_share::CutError;
use quipu::replicate_source::{Boundary, Frame, Session, StreamRequest};
use quipu::replicate_wire::event;
use serde_json::json;
use tokio::sync::mpsc;

use crate::{SharedStore, base::AppError, feed_stream::stream_slot};

#[path = "replicate_owner.rs"]
#[cfg(unix)]
pub(super) mod owner;

#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum Request {
    Legacy(StreamRequest),
    #[cfg(unix)]
    Owner(owner::OwnerRequest),
}

#[cfg(not(unix))]
type OwnerStream = ();
#[cfg(unix)]
type OwnerStream = (
    std::sync::Arc<owner::Owner>,
    tokio::sync::watch::Receiver<()>,
);

/// Transactions read per poll.
const POLL_TXS: usize = 64;
/// A signed coverage frame is sent at least this often while idle.
const HEARTBEAT: Duration = Duration::from_secs(15);
/// Frames buffered for a slow follower before the producer waits.
const FRAME_BUFFER: usize = 64;
/// Challenges a session holds unanswered before further ones are refused.
const CHALLENGE_BUFFER: usize = 8;
/// How long a relay waits for its upstream proof before a child's challenge
/// goes unanswered (the child's freshness then stays UNKNOWN).
const UPSTREAM_PROOF_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(1_000)
} else {
    Duration::from_secs(5)
};

/// A child's challenge, with the relay's fresh upstream proof when relayed,
/// and when its 202 was decided (aegis-awpw stage timing).
type Challenge = ([u8; 16], Option<i64>, Instant);

/// An open session: where its challenges go, and its relay if it has one.
#[derive(Clone)]
struct Entry {
    source: Source,
    access: Access,
    challenges: mpsc::Sender<Challenge>,
    relay: Option<std::sync::Arc<crate::relay::Relay>>,
}

#[derive(Clone)]
struct Source {
    store: SharedStore,
    boundary: Boundary,
    #[cfg(unix)]
    owner: Option<std::sync::Arc<owner::Owner>>,
}

impl Source {
    async fn ended_reason(&self) -> Result<Option<&'static str>, AppError> {
        let boundary = self.boundary.clone();
        #[cfg(unix)]
        if let Some(owner) = &self.owner {
            return owner.ended(boundary).await;
        }
        let check = move |read: &quipu::Store| {
            // A revoked admission releases no buffered proof and takes no challenge.
            read.ownership_state()?;
            boundary.ended_reason(read).map_err(AppError::from)
        };
        if let Some(lane) = &self.store.readers.replication {
            lane.run(check).await
        } else {
            let store = self.store.clone();
            crate::admission::read_blocking(move || check(&store.read())).await
        }
    }
}

type Registry = Mutex<HashMap<String, Entry>>;

fn sessions() -> &'static Registry {
    static SESSIONS: OnceLock<Registry> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Unregisters a session when its producer task ends, however it ends.
struct Registered(String);

impl Drop for Registered {
    fn drop(&mut self) {
        if let Ok(mut map) = sessions().lock() {
            map.remove(&self.0);
        }
    }
}

/// Admitted resumes whose client named no log epoch, whatever the answer. One
/// unlabelled series: it says that such clients remain, never which ones.
static RESUMES_WITHOUT_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn render(out: &mut String) {
    use std::fmt::Write as _;
    let _ = writeln!(
        out,
        "# HELP quipu_replicate_resumes_without_epoch_total Stream requests with a nonzero since and no expected_log_epoch.\n\
         # TYPE quipu_replicate_resumes_without_epoch_total counter\n\
         quipu_replicate_resumes_without_epoch_total {}",
        RESUMES_WITHOUT_EPOCH.load(Ordering::Relaxed)
    );
}

fn unavailable(error: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::RETRY_AFTER, "60")],
        axum::Json(json!({"error": error, "retry_after_secs": 60})),
    )
        .into_response()
}

fn session_id() -> Option<String> {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).ok()?;
    Some(hex::encode(bytes))
}

fn sse(frame: Frame) -> Event {
    Event::default().event(frame.event).data(frame.data)
}

pub(crate) async fn http_stream(
    state: State<SharedStore>,
    headers: axum::http::HeaderMap,
    axum::Json(request): axum::Json<Request>,
) -> Response {
    let shapes = headers.get("x-quipu-shapes").is_some_and(|v| v == "v1");
    match request {
        Request::Legacy(request) => open_stream(state, axum::Json(request), shapes).await,
        #[cfg(unix)]
        Request::Owner(request) => owner::open(state.0, headers, request).await,
    }
}

#[cfg(test)]
async fn stream(state: State<SharedStore>, request: axum::Json<StreamRequest>) -> Response {
    open_stream(state, request, false).await
}

async fn open_stream(
    State(store): State<SharedStore>,
    axum::Json(request): axum::Json<StreamRequest>,
    shapes: bool,
) -> Response {
    let Some(access) = Access::admit(&request.graphs, &request.context_graphs).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if shapes && !access.allows_shapes() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.resumes_without_epoch() {
        RESUMES_WITHOUT_EPOCH.fetch_add(1, Ordering::Relaxed);
    }
    let Some(slot) = stream_slot() else {
        return unavailable("stream_capacity_exhausted");
    };
    // The stream key is the source's signing identity; a source without one
    // cannot sign coverage, so it serves no stream rather than an unsigned one.
    let identity = {
        let writer = store.clone();
        let read = crate::base::blocking(move || Ok(writer.writer.lock().signing_identity())).await;
        match read {
            Ok(Some(identity)) => identity,
            Ok(None) => return unavailable("stream_signing_unavailable"),
            Err(error) => return error.into_response(),
        }
    };
    let Some(id) = session_id() else {
        return unavailable("stream_session_unavailable");
    };
    let relay = store.relay.clone();
    let opened = {
        let store = store.clone();
        let id = id.clone();
        let relay = relay.clone();
        crate::admission::read_blocking(move || {
            let read = store.read();
            Ok(match &relay {
                // A relay serves in its source's numbering, inside its scope.
                Some(relay) => Session::open_relay(
                    &read,
                    &request,
                    (&relay.graphs, &relay.context_graphs),
                    id,
                    identity,
                ),
                None => Session::open(&read, &request, id, identity),
            })
        })
        .await
    };
    let (session, first) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(CutError::Refused(error))) => return AppError::from(error).into_response(),
        Ok(Err(CutError::Aborted(reason))) => {
            return unavailable(&format!("stream_aborted: {}", reason.as_str()));
        }
        Err(error) => return error.into_response(),
    };
    start(store, session, first, access, slot, shapes, None).await
}

async fn start(
    store: SharedStore,
    mut session: Session,
    first: Frame,
    access: Access,
    slot: tokio::sync::OwnedSemaphorePermit,
    shapes: bool,
    owner: Option<OwnerStream>,
) -> Response {
    let id = session.id().to_owned();
    let relay = store.relay.clone();
    let source = Source {
        #[cfg(unix)]
        owner: owner.as_ref().map(|(owner, _)| owner.clone()),
        store: store.clone(),
        boundary: session.boundary(),
    };
    let (frames, received) = mpsc::channel::<Frame>(FRAME_BUFFER);
    if shapes {
        access.include_shapes(&mut session);
    }
    let (challenges, inbox) = mpsc::channel::<Challenge>(CHALLENGE_BUFFER);
    if let Ok(mut map) = sessions().lock() {
        map.insert(
            id.clone(),
            Entry {
                source: source.clone(),
                challenges,
                relay,
                access: access.clone(),
            },
        );
    }
    let registered = Registered(id);
    if frames.send(first).await.is_err() {
        return unavailable("stream_closed");
    }
    let producer_access = access.clone();
    let check_all = owner.is_some();
    tokio::spawn(async move {
        let _registered = registered;
        let _slot = slot;
        #[cfg(unix)]
        if let Some((owner, hints)) = owner {
            owner::produce(owner, session, frames, inbox, hints).await;
            return;
        }
        produce(store, session, frames, inbox, producer_access, shapes).await;
    });
    let output = unfold(
        (received, access, source),
        move |(mut received, access, source)| async move {
            let frame = received.recv().await?;
            if !access.allowed().await {
                return None;
            }
            // A slow client may still have pre-cutover proofs in the buffer.
            // This also guards idle heartbeats, which reuse prior coverage.
            if (check_all || matches!(frame.event, event::SESSION | event::COVERAGE))
                && source.ended_reason().await.ok()?.is_some()
            {
                return None;
            }
            Some((Ok::<_, Infallible>(sse(frame)), (received, access, source)))
        },
    );
    Sse::new(output).into_response()
}

/// The session's producer: poll, send, then wait for a commit, a challenge or
/// the heartbeat. Ends when the follower goes away, the session ends, or the
/// store cannot be read (the follower resumes from its cursor).
async fn produce(
    store: SharedStore,
    mut session: Session,
    frames: mpsc::Sender<Frame>,
    mut inbox: mpsc::Receiver<Challenge>,
    access: Access,
    shapes: bool,
) {
    // Subscribe BEFORE the first read so no commit falls between them.
    let mut hints = store.commit_wake.subscribe();
    hints.borrow_and_update();
    let mut nonces: VecDeque<Challenge> = VecDeque::new();
    // aegis-awpw: the wait for a hinted commit runs beside the select, so a
    // challenge that arrives during a write is still taken and answered.
    let (commit_done, mut commit_finished) = mpsc::channel::<Result<(), AppError>>(1);
    let mut waiting = false;
    loop {
        let front = nonces.front().copied();
        if let Some((_, Some(proof), _)) = front {
            session.upstream_proof(proof);
        }
        let nonce = front.map(|(nonce, _, _)| nonce);
        let requested = Instant::now();
        let polled = {
            let store = store.clone();
            let access = access.clone();
            let upstream = store.relay.clone().filter(|_| shapes);
            let poll = move |read: &quipu::Store| {
                let admitted = Instant::now();
                if !access.check() {
                    return Err(AppError::from(quipu::Error::PolicyDenied(
                        "replication denied".into(),
                    )));
                }
                let result = match upstream {
                    Some(relay) => {
                        relay.with_verified_shapes(read, || session.poll(read, POLL_TXS, nonce))
                    }
                    None => session.poll(read, POLL_TXS, nonce),
                }
                .map_err(AppError::from);
                Ok((session, result, admitted, admitted.elapsed()))
            };
            if let Some(lane) = &store.readers.replication {
                lane.run(poll).await
            } else {
                crate::admission::read_blocking(move || poll(&store.read())).await
            }
        };
        let Ok((returned, result, admitted, polling)) = polled else {
            return;
        };
        session = returned;
        if nonce.is_some() {
            timing::observe(
                Stage::Admission,
                admitted.saturating_duration_since(requested),
            );
            timing::observe(Stage::Poll, polling);
        }
        let Ok((batch, answered)) = result else {
            return;
        };
        let answered_at = if answered {
            nonces.pop_front().map(|(_, _, accepted)| accepted)
        } else {
            None
        };
        let sent_any = !batch.is_empty();
        for frame in batch {
            if frames.send(frame).await.is_err() {
                return;
            }
        }
        if let Some(accepted) = answered_at {
            timing::observe(Stage::Answer, accepted.elapsed());
        }
        if session.ended() {
            return;
        }
        // More may be waiting (a full page, or a nonce still to answer).
        if sent_any || !nonces.is_empty() {
            continue;
        }
        loop {
            tokio::select! {
                changed = hints.changed(), if !waiting => {
                    if changed.is_err() {
                        return;
                    }
                    // Wait for the hinted commit to finish before reading it,
                    // without holding up challenges (aegis-awpw): a challenge is
                    // answered from the committed head and needs only a read
                    // permit, never the writer lock.
                    waiting = true;
                    let writer = store.clone();
                    let done = commit_done.clone();
                    tokio::spawn(async move {
                        let finished = crate::base::blocking(move || {
                            drop(writer.writer.lock());
                            Ok(())
                        })
                        .await;
                        let _ = done.send(finished).await;
                    });
                }
                finished = commit_finished.recv(), if waiting => {
                    waiting = false;
                    if !matches!(finished, Some(Ok(()))) {
                        return;
                    }
                    break;
                }
                nonce = inbox.recv() => match nonce {
                    Some(nonce) => {
                        timing::observe(Stage::Inbox, nonce.2.elapsed());
                        nonces.push_back(nonce);
                        break;
                    }
                    None => return,
                },
                // The follower went away: free its slot and session now.
                () = frames.closed() => return,
                () = tokio::time::sleep(HEARTBEAT) => {
                    if let Some(heartbeat) = session.heartbeat_checked()
                        && frames.send(heartbeat).await.is_err()
                    {
                        return;
                    }
                    break;
                }
            }
        }
    }
}

/// A freshness challenge for an open session.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChallengeRequest {
    session: String,
    /// 16 bytes, hex.
    nonce: String,
}

pub(crate) async fn challenge(axum::Json(request): axum::Json<ChallengeRequest>) -> Response {
    let Some(nonce) = hex::decode(&request.nonce)
        .ok()
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
    else {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "nonce must be 16 bytes of hex"})),
        )
            .into_response();
    };
    let entry = sessions()
        .lock()
        .ok()
        .and_then(|map| map.get(&request.session).cloned());
    let Some(Entry {
        source,
        access,
        challenges: sender,
        relay,
    }) = entry
    else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": "no open stream session with that id"})),
        )
            .into_response();
    };
    if !access.challenge().await {
        return StatusCode::FORBIDDEN.into_response();
    }
    match source.ended_reason().await {
        Ok(None) => {}
        Ok(Some(reason)) => {
            // Dropping the registry sender wakes the idle producer even when
            // the owner write never signals the legacy commit channel.
            if let Ok(mut map) = sessions().lock() {
                map.remove(&request.session);
            }
            return (StatusCode::CONFLICT, axum::Json(json!({"error": reason}))).into_response();
        }
        Err(error) => return error.into_response(),
    }
    if let Some(relay) = relay {
        // §6, freshness per hop: the child's nonce reaches its session only
        // with an upstream proof requested after it arrived.
        if sender.capacity() == 0 {
            return too_many();
        }
        let accepted = Instant::now();
        tokio::spawn(async move {
            if let Some(proof) = relay.fresh_proof(UPSTREAM_PROOF_WAIT).await {
                let _ = sender.send((nonce, Some(proof), accepted)).await;
            }
        });
        return (
            StatusCode::ACCEPTED,
            axum::Json(json!({"session": request.session})),
        )
            .into_response();
    }
    match sender.try_send((nonce, None, Instant::now())) {
        Ok(()) => (
            StatusCode::ACCEPTED,
            axum::Json(json!({"session": request.session})),
        )
            .into_response(),
        Err(mpsc::error::TrySendError::Full(_)) => too_many(),
        Err(mpsc::error::TrySendError::Closed(_)) => (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": "the stream session has ended"})),
        )
            .into_response(),
    }
}

fn too_many() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        axum::Json(json!({"error": "too many unanswered challenges on this session"})),
    )
        .into_response()
}

#[cfg(test)]
#[path = "replicate_stream_tests.rs"]
mod tests;
