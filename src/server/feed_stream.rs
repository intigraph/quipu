//! Commit-driven transport over existing logs; no shadow log or implicit ACK.

use std::{
    collections::VecDeque,
    convert::Infallible,
    sync::{Arc, OnceLock},
    time::Duration,
};

use axum::{
    Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response, Sse, sse::KeepAlive},
    routing::get,
};
use futures::stream::unfold;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

use quipu::store::changes::member::MemberSpec;

use super::{
    SharedStore,
    base::blocking,
    event_cursor::{fits_frame, resume_offset, validate_frame},
    feed,
};

#[path = "feed_fluent.rs"]
mod feed_fluent;
#[path = "feed_frame.rs"]
mod feed_frame;
#[path = "feed_gate.rs"]
mod feed_gate;
#[path = "feed_hub.rs"]
pub(crate) mod feed_hub;
#[path = "feed_oversized.rs"]
mod feed_oversized;
#[path = "feed_progress.rs"]
mod feed_progress;
#[path = "feed_ws.rs"]
pub(crate) mod feed_ws;
pub(crate) use feed_fluent::FluentFeed;
pub(crate) use feed_frame::{FeedFrame, chunk_transaction};
pub(crate) use feed_progress::scope_ok;

/// The change and event feeds, as server-sent events and over one WebSocket.
pub(crate) fn routes() -> Router<SharedStore> {
    Router::new()
        .route("/events/stream", get(events_stream))
        .route("/changes/stream", get(changes_stream))
        .route("/feed/ws", get(feed_ws::feed_ws))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Params {
    since: Option<i64>,
    /// Opt-in fresh empty-range proofs for one named graph and predicate.
    #[serde(default)]
    progress: bool,
    /// ROOT event stream only: end with an error frame, before any event,
    /// when retention deleted history this cursor's filter would match.
    #[serde(default)]
    require_history: bool,
    types: Option<String>,
    group: Option<String>,
    graph: Option<String>,
    /// Comma-separated predicate IRIs (change stream only, aegis-n0wc.3).
    predicate: Option<String>,
    /// Comma-separated subject IRIs (change stream only, aegis-n0wc.3).
    subject: Option<String>,
    /// One `<predicate> <term>` membership condition (change stream only,
    /// aegis-n0wc.3).
    member: Option<String>,
}

impl Params {
    /// The in-memory record filter the hub applies for this change stream.
    pub(crate) fn record_filter(&self) -> feed_hub::RecordFilter<'_> {
        fn set(list: Option<&str>) -> Option<std::collections::HashSet<&str>> {
            list.and_then(feed::term_list)
                .map(|items| items.into_iter().collect())
        }
        feed_hub::RecordFilter {
            graph: self.graph.as_deref(),
            predicates: set(self.predicate.as_deref()),
            subjects: set(self.subject.as_deref()),
            member: None,
        }
    }
}

/// Hold this change stream's `member` condition on the hub, so it is
/// evaluated on every commit while the stream lives; refused when the hub is
/// at its condition limit. `scope_ok` has already parsed the condition.
pub(crate) fn member_lease(
    store: &SharedStore,
    params: &Params,
) -> Result<Option<feed_hub::MemberLease>, String> {
    let Some(text) = params.member.as_deref() else {
        return Ok(None);
    };
    let spec = MemberSpec::parse(text).map_err(|e| e.to_string())?;
    feed_hub::Hub::of(store).lease_member(spec).map(Some)
}

pub(crate) struct Cursor {
    store: SharedStore,
    hints: watch::Receiver<()>,
    offset: i64,
    params: Params,
    changes: bool,
    wait: bool,
    terminal: bool,
    /// Frames of one chunked transaction still to send, in order.
    pending: VecDeque<FeedFrame>,
    /// The frames of a transaction too large to hold, built as they are sent.
    oversized: Option<feed_oversized::OversizedFrames>,
    /// A change stream is served from the shared reader (`feed_hub`) once
    /// its first page has been read from the store (which validates the
    /// graph); it then waits on the hub's head instead of its own hint.
    hub: Option<(Arc<feed_hub::Hub>, watch::Receiver<i64>)>,
    /// How far the hub's ring has been searched for this stream's graph.
    scanned: i64,
    /// The hub's hold on this stream's `member` condition. A member stream
    /// without one is served from the store only, never unfiltered.
    member: Option<feed_hub::MemberLease>,
    progress_lease: Option<feed_hub::ProgressLease>,
    progress_source: Option<Value>,
    progress_observed: f64,
    /// A graph-scoped caller's grant, rechecked before every frame.
    gate: Option<crate::auth::replication_access::Access>,
    /// The last id delivered, where a revoked subscription leaves its cursor.
    delivered: i64,
    /// A fluent-value subscription (`feed_fluent`) instead of a page feed.
    pub(crate) fluent: Option<FluentFeed>,
    _slot: Option<OwnedSemaphorePermit>,
}

pub(crate) async fn events_stream(
    state: State<SharedStore>,
    headers: HeaderMap,
    params: Query<Params>,
) -> Response {
    stream(state.0, &headers, params.0, false).await
}

pub(crate) async fn changes_stream(
    state: State<SharedStore>,
    headers: HeaderMap,
    params: Query<Params>,
) -> Response {
    stream(state.0, &headers, params.0, true).await
}

async fn stream(
    store: SharedStore,
    headers: &HeaderMap,
    params: Params,
    changes: bool,
) -> Response {
    let scope = crate::auth::replication_access::Scope::current();
    scoped_stream(store, headers, params, changes, &scope).await
}

async fn scoped_stream(
    store: SharedStore,
    headers: &HeaderMap,
    params: Params,
    changes: bool,
    scope: &crate::auth::replication_access::Scope,
) -> Response {
    let Ok(last) = headers.get("last-event-id").map(|v| v.to_str()).transpose() else {
        return (StatusCode::BAD_REQUEST, "invalid Last-Event-ID").into_response();
    };
    let offset = match resume_offset(params.since, last) {
        Ok(offset) => offset,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    if !scope_ok(&params, changes) {
        return (
            StatusCode::BAD_REQUEST,
            "unsupported or oversized feed scope",
        )
            .into_response();
    }
    let Some(slot) = stream_slot() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "stream capacity exhausted; reconnect later",
        )
            .into_response();
    };
    let member = match member_lease(&store, &params) {
        Ok(member) => member,
        Err(message) => return (StatusCode::SERVICE_UNAVAILABLE, message).into_response(),
    };
    let mut cursor = Cursor::open(store, offset, params, changes, Some(slot));
    cursor.member = member;
    if let Err(message) = cursor.authorize(scope).await {
        return (StatusCode::FORBIDDEN, message).into_response();
    }
    let output = unfold(cursor, |mut cursor| async move {
        let frame = cursor.next_frame().await?;
        Some((Ok::<_, Infallible>(frame.into_sse()), cursor))
    });
    Sse::new(output)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

impl Cursor {
    /// A subscription from `offset`. `slot` is the stream slot when the
    /// cursor is a connection of its own (SSE); a WebSocket connection holds
    /// one slot for all of its subscriptions.
    pub(crate) fn open(
        store: SharedStore,
        offset: i64,
        params: Params,
        changes: bool,
        slot: Option<OwnedSemaphorePermit>,
    ) -> Self {
        // Subscribe BEFORE the first log read so a concurrent commit cannot
        // fall between the empty read and registering interest.
        let mut hints = store.commit_wake.subscribe();
        hints.borrow_and_update();
        Self {
            store,
            hints,
            offset,
            params,
            changes,
            wait: false,
            terminal: false,
            pending: VecDeque::new(),
            oversized: None,
            hub: None,
            scanned: 0,
            member: None,
            progress_lease: None,
            progress_source: None,
            progress_observed: 0.0,
            gate: None,
            delivered: offset,
            fluent: None,
            _slot: slot,
        }
    }

    /// The last cursor this subscription delivered.
    pub(crate) fn offset(&self) -> i64 {
        self.offset
    }

    /// [`Cursor::next_frame`] before the subscription's grant recheck.
    async fn next_ungated(&mut self) -> Option<FeedFrame> {
        if let Some(frame) = self.pending.pop_front() {
            return Some(frame);
        }
        if let Some(frames) = &mut self.oversized {
            match frames.next().await {
                Ok(Some(frame)) => return Some(frame),
                Ok(None) => self.oversized = None,
                Err(last) => {
                    self.oversized = None;
                    self.terminal = true;
                    self.offset = self.delivered;
                    return Some(last);
                }
            }
        }
        if self.terminal {
            return None;
        }
        if self.fluent.is_some() {
            return self.next_fluent().await;
        }
        loop {
            if self.wait
                && let Some((_, head)) = self.hub.as_mut()
            {
                // The hub crosses the writer barrier and reads once for every
                // stream; this one only waits for the ring's head to move.
                let _ = tokio::time::timeout(Duration::from_secs(3600), head.changed()).await;
            } else if self.wait {
                // Hourly metadata reconcile covers external writers that did
                // not install this serving connection's hook. Heartbeats do
                // not query the store. No per-connection polling loop.
                let _ = tokio::time::timeout(Duration::from_secs(3600), self.hints.changed()).await;
                let writer = self.store.clone();
                if blocking(move || {
                    // Do not settle a request attestation: this is a pure
                    // synchronization barrier, not an authenticated write.
                    drop(writer.writer.lock());
                    Ok(())
                })
                .await
                .is_err()
                {
                    self.terminal = true;
                }
            }
            if self.terminal {
                return Some(FeedFrame::error(
                    "feed read unavailable; reconnect from last applied cursor",
                ));
            }
            if let Some((_, head)) = self.hub.as_mut() {
                head.borrow_and_update();
            }
            let served = match &self.hub {
                Some((hub, _))
                    if self.changes && (self.params.member.is_none() || self.member.is_some()) =>
                {
                    let mut filter = self.params.record_filter();
                    if self.store.local_catalog.get().is_some()
                        && filter.graph == Some(quipu::schema::ROOT_GRAPH_IRI)
                    {
                        filter.graph = Some("ROOT");
                    }
                    filter.member = self.member.as_ref().map(|lease| &lease.spec);
                    hub.serve_filtered(self.offset, &filter, &mut self.scanned)
                }
                _ => feed_hub::Serve::CatchUp,
            };
            // A store page may start past the cursor, over transactions the
            // ring or an earlier page proved hold nothing for this stream.
            let mut floor = self.offset;
            if let feed_hub::Serve::Refused(body) = &served {
                self.terminal = true;
                return Some(FeedFrame::error(&body.to_string()));
            }
            let mut oversized = None;
            let page = if let feed_hub::Serve::Page(body) = served {
                Ok(axum::Json(body))
            } else if matches!(served, feed_hub::Serve::Wait) {
                if let Some(frame) = self.progress_frame() {
                    return Some(frame);
                }
                self.wait = true;
                continue;
            } else if self.changes {
                if let Some((hub, _)) = &self.hub {
                    hub.catchup_reads
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                floor = self.offset.max(self.scanned);
                let params = serde_json::from_value(
                    json!({"since": floor, "limit": 1, "capture": "old_and_new_values", "graph": self.params.graph, "predicate": self.params.predicate, "subject": self.params.subject, "member": self.params.member}),
                );
                match params {
                    Ok(params) => {
                        let delivered = Some(self.offset);
                        feed::changes_read(&self.store, headers_for_feed(), params, delivered)
                            .await
                            .map(|read| match read {
                                feed::ChangesRead::Page(page) => axum::Json(page),
                                feed::ChangesRead::Oversized(tx) => {
                                    let page = tx.page.clone();
                                    oversized = Some(tx);
                                    axum::Json(page)
                                }
                            })
                    }
                    Err(_) => unreachable!("constructed change params"),
                }
            } else {
                let params = serde_json::from_value(
                    json!({"since": self.offset, "limit": 1, "types": self.params.types, "group": self.params.group, "graph": self.params.graph}),
                );
                match params {
                    // A named graph streams from its own log; ROOT from `/events`.
                    Ok(params) if self.params.graph.is_some() => {
                        feed::events_graph_get(
                            State(self.store.clone()),
                            headers_for_feed(),
                            Query(params),
                        )
                        .await
                    }
                    Ok(params) => {
                        feed::events_get(
                            State(self.store.clone()),
                            headers_for_feed(),
                            Query(params),
                        )
                        .await
                    }
                    Err(_) => unreachable!("constructed event params"),
                }
            };
            let mut body = match page {
                Ok(page) => page.0,
                Err(error) => {
                    self.terminal = true;
                    return Some(feed_oversized::read_refused(&error));
                }
            };
            if self.changes {
                crate::protection::local_changes(&self.store, &mut body);
            }
            // Checked on every page, empty ones included, so a cursor whose
            // whole remaining history was pruned still stops.
            if self.params.require_history && body["history_lost"].as_bool() == Some(true) {
                self.terminal = true;
                return Some(FeedFrame::error(&format!(
                    "history lost: events after cursor {} were pruned through offset {}; \
                     restore history or move the checkpoint",
                    self.offset, body["pruned_through"]
                )));
            }
            // The first store page validated this stream's graph: from here
            // on it is served from the shared reader.
            let attached = self.changes && self.hub.is_none();
            if attached {
                let hub = feed_hub::Hub::of(&self.store);
                let head = hub.watch();
                if self.params.progress {
                    self.progress_lease = Some(hub.progress_lease());
                }
                self.hub = Some((hub, head));
            }
            if self.params.progress {
                let source = body["source"].clone();
                if self
                    .progress_source
                    .as_ref()
                    .is_some_and(|old| *old != source)
                {
                    self.terminal = true;
                    return Some(FeedFrame::error(
                        "change source changed; rebootstrap required",
                    ));
                }
                self.progress_source = Some(source);
            }
            let key = if self.changes {
                "next_tx"
            } else {
                "next_offset"
            };
            let next = body.get(key).and_then(Value::as_i64).unwrap_or(self.offset);
            if next <= floor {
                // An empty store page proves no in-scope transaction up to its
                // watermark: the stream need not search below it again, so a
                // quiet graph behind the ring floor reaches the ring instead of
                // re-reading the store on every unrelated commit. The cursor
                // itself does not move.
                if self.changes
                    && let Some(watermark) = body.get("watermark_tx").and_then(Value::as_i64)
                {
                    self.scanned = self.scanned.max(watermark);
                }
                // Catch-up can finish at a quiet head. Do not wait for a new
                // commit before publishing an already-complete observation.
                if let Some(frame) = self.progress_frame() {
                    return Some(frame);
                }
                // A stream that just attached asks the hub before it waits, so
                // a commit the hub read meanwhile is not slept through.
                self.wait = !attached;
                continue;
            }
            if floor != self.offset {
                // The page answers this stream's cursor, as a ring page does.
                body["since"] = json!(self.offset);
            }
            if let Some(tx) = oversized {
                match feed_oversized::OversizedFrames::open(*tx, &body, next).await {
                    Ok(Some((begin, frames))) => {
                        self.offset = next;
                        self.wait = false;
                        self.oversized = Some(frames);
                        return Some(begin);
                    }
                    Ok(None) => {}
                    Err(refusal) => {
                        self.terminal = true;
                        return Some(refusal);
                    }
                }
            }
            if self.changes && body["records"].as_array().is_some_and(Vec::is_empty) {
                // A member walk that reached its bound and kept nothing, or
                // transactions all of graphs served elsewhere: `(floor, next]`
                // holds nothing for this stream. Search on from there.
                self.scanned = self.scanned.max(next);
                self.wait = false;
                continue;
            }
            let data = body.to_string();
            if self.changes && !fits_frame(&data) {
                match chunk_transaction(&body, next) {
                    Ok(frames) => {
                        self.offset = next;
                        self.wait = false;
                        self.pending = frames;
                    }
                    Err(refusal) => {
                        self.terminal = true;
                        self.pending.push_back(refusal);
                    }
                }
                return self.pending.pop_front();
            }
            if validate_frame(self.offset, next, &data).is_err() {
                self.terminal = true;
                return Some(FeedFrame::error(
                    "feed page exceeds frame budget; cursor not acknowledged",
                ));
            }
            self.offset = next;
            self.wait = false;
            // This ID acknowledges only delivery. Changes IDs are transaction
            // IDs; never POST them to /events/commit (event offsets).
            return Some(FeedFrame {
                event: if self.changes {
                    "quipu.changes"
                } else {
                    "quipu.events"
                },
                id: Some(next),
                data,
            });
        }
    }
}

/// One of the 64 slots every long-lived feed stream holds while it sends,
/// or `None` when all are taken.
pub(crate) fn stream_slot() -> Option<OwnedSemaphorePermit> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOTS
        .get_or_init(|| Arc::new(Semaphore::new(64)))
        .clone()
        .try_acquire_owned()
        .ok()
}

fn headers_for_feed() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("x-quipu-client", "event-stream".parse().unwrap());
    headers
}

#[cfg(test)]
#[path = "feed_stream_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "feed_boundary_tests.rs"]
mod boundary_tests;

#[cfg(test)]
#[path = "feed_history_tests.rs"]
mod history_tests;
#[cfg(test)]
#[path = "feed_resume_tests.rs"]
mod resume_tests;
