//! The source's side of the scoped replication stream (`local-sync-mode.md`
//! §5 and §6): the frames of one stream session, built from the store with no
//! I/O of its own. The server route (`server/replicate.rs`) drives it; tests
//! drive it directly into the applier.
//!
//! - **Scope.** The same graphs an as-of share would serve, resolved by the
//!   same rules (`asof_share::scope_lists` and `resolve_graphs`), and the same
//!   scope digest, so a replica bootstrapped from a share tails exactly it.
//! - **Snapshot.** Each poll reads its page and the head in ONE read
//!   transaction. Coverage `W` is that head when the page held every
//!   transaction after the cursor, and the page's last transaction when it was
//!   cut short. Sessions carrying shapes defer coverage until the full page.
//! - **Challenge.** A nonce is answered only by a poll that read after the
//!   challenge arrived and reached the head, so its `W` was observed after
//!   receipt. A short page leaves the nonce for the next poll.
//! - **Open.** The opening epoch and the scope checks are one snapshot, epoch
//!   first, so a change committed during the open is caught by `epoch_end`.
//! - **Epoch.** A poll that finds a different store or log epoch than the
//!   session opened on ends the session with a signed `epoch_end`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value as Json, json};

use crate::asof_share::{CutError, refuse_frozen, resolve_graphs, scope_digest, scope_lists};
use crate::error::{Error, Result};
use crate::feed_parts::{PartBuilder, RecordTooLarge, fits_frame_len};
use crate::replicate_wire::{Signed, event, message};
use crate::signing::SigningIdentity;
use crate::store::Store;
use crate::store::changes::Capture;

#[path = "replicate_boundary.rs"]
mod boundary;
#[path = "replicate_page.rs"]
mod page;
pub use boundary::Boundary;

#[path = "replicate_heartbeat.rs"]
mod heartbeat;
use crate::replicate_shapes as shapes;

/// What a follower asks the stream for.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamRequest {
    /// The scope graphs (registered, committed), as for an as-of share.
    pub graphs: Vec<String>,
    /// Context graphs the scope needs; their records are streamed too.
    #[serde(default)]
    pub context_graphs: Vec<String>,
    /// The follower's cursor: the stream continues after it.
    pub since: i64,
    /// The source lineage the follower holds; a mismatch is a refusal.
    pub expected_store_id: String,
}

/// One frame, as the transport sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The SSE event name (`replicate_wire::event`).
    pub event: &'static str,
    /// The frame's data, exactly as sent.
    pub data: String,
}

/// The source's transfer limits (local-sync-mode.md §6). A transaction over
/// `tx_max_rows` or `tx_max_bytes` in scope ends the session with
/// `tx_too_large` and the cursor unchanged; recovery is a re-bootstrap from an
/// as-of share at or after it. A poll stops adding transactions once the page
/// would pass `page_max_rows` or `page_max_bytes` (one transaction that
/// fits the transaction limits is always taken).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most in-scope records one transaction may carry.
    pub tx_max_rows: u64,
    /// Most encoded bytes one transaction's in-scope records may take, as an
    /// upper bound counted before they are built (`Store::tx_encoded_bound`).
    pub tx_max_bytes: u64,
    /// Rows one poll reads before it stops adding transactions.
    pub page_max_rows: u64,
    /// Encoded bytes (the same bound) one poll reads before it stops.
    pub page_max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tx_max_rows: 100_000,
            tx_max_bytes: 64 << 20,
            page_max_rows: 10_000,
            page_max_bytes: 16 << 20,
        }
    }
}

/// One stream session at the source.
pub struct Session {
    id: String,
    identity: Arc<SigningIdentity>,
    store_id: String,
    log_epoch: String,
    boundary: Boundary,
    ownership: crate::store::OwnershipState,
    scope: String,
    graphs: Vec<i64>,
    since: i64,
    cursor: i64,
    coverage: Option<i64>,
    shapes: bool,
    shape_view: Option<shapes::View>,
    shapes_revision: Option<String>,
    seq: u64,
    ended: bool,
    part_max_len: Option<usize>,
    limits: Limits,
    /// A relay: the store is a replica, served in its source's numbering.
    relay: bool,
    /// A relay's fresh upstream proof (`W_up`), not yet spent on a nonce.
    upstream_proof: Option<i64>,
}

impl Session {
    /// Open a session on `store` for `request`, returning it and its signed
    /// opening frame. `id` must be unpredictable (128 random bits, hex).
    ///
    /// # Errors
    /// [`CutError::Refused`] for a scope the source does not serve, a lineage
    /// mismatch, a cursor ahead of the source, or a cursor from before a
    /// migration of a graph in the scope ([`Error::MemberMigrationBoundary`]).
    pub fn open(
        store: &Store,
        request: &StreamRequest,
        id: String,
        identity: Arc<SigningIdentity>,
    ) -> std::result::Result<(Self, Frame), CutError> {
        Self::open_between(store, request, id, identity, || ())
    }

    /// [`Session::open`], running `between` after the epoch is read and before
    /// the scope is checked (tests interleave a concurrent write there).
    ///
    /// The epoch and every check are read in ONE read transaction, epoch
    /// first: a freeze or other history change that commits during the open
    /// either precedes the whole snapshot (and is refused or served in its new
    /// epoch) or follows it, in which case the session carries the OLD epoch
    /// and its first poll ends it with `epoch_end`. It can never open on the
    /// new epoch with a scope checked before the change.
    fn open_between(
        store: &Store,
        request: &StreamRequest,
        id: String,
        identity: Arc<SigningIdentity>,
        between: impl FnOnce(),
    ) -> std::result::Result<(Self, Frame), CutError> {
        let (scope, context) = scope_lists(&request.graphs, &request.context_graphs)?;
        let read = store
            .conn
            .is_autocommit()
            .then(|| store.conn.unchecked_transaction())
            .transpose()?;
        let log_epoch = store.log_epoch()?;
        let ownership = store.ownership_state()?;
        between();
        let store_id = store.store_id()?;
        if store_id != request.expected_store_id {
            return Err(refused("replication source store identity mismatch"));
        }
        if request.since < 0 || request.since > store.latest_tx_id()? {
            return Err(refused("the cursor is not a transaction of this source"));
        }
        let boundary = Boundary::open(store, log_epoch.clone(), &scope, &context)?;
        let resolved = resolve_graphs(store, &scope, &context)?;
        refuse_frozen(store, &resolved)?;
        let graphs: Vec<i64> = resolved.into_iter().map(|(_, id)| id).collect();
        // The first poll would refuse such a cursor too, but only by closing a
        // stream that has already opened. A captured owner cut (its caller's
        // transaction) has its own cursor rules (`poll_owner`).
        if read.is_some() {
            let head = store.latest_tx_id()?;
            store.check_member_migration_boundary(request.since, head, Some(&graphs))?;
        }
        drop(read);
        let session = Self {
            id,
            identity,
            store_id,
            boundary,
            ownership,
            log_epoch,
            scope: scope_digest(&scope, &context),
            graphs,
            since: request.since,
            cursor: request.since,
            coverage: None,
            shapes: false,
            shape_view: None,
            shapes_revision: None,
            seq: 0,
            ended: false,
            part_max_len: None,
            limits: Limits::default(),
            relay: false,
            upstream_proof: None,
        };
        let frame = session.session_frame();
        Ok((session, frame))
    }

    /// Placement admission captured for this session; INACTIVE is legacy
    /// compatibility, never an ownership-authorized capability.
    #[must_use]
    pub fn ownership_state(&self) -> crate::store::OwnershipState {
        self.ownership
    }

    /// The session id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The scope digest the session serves.
    #[must_use]
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Whether the session has ended (its epoch ended, or a transaction cannot
    /// be framed); the transport closes it after the last frame.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// A relay's upstream proof: the relay's own challenge, sent AFTER the
    /// child's challenge arrived, was accepted upstream at coverage
    /// `watermark` (§6, "Freshness, per hop"). The next child nonce may then
    /// be answered once the relay holds that coverage; one proof answers one
    /// nonce. A relay answers no nonce without one.
    pub fn upstream_proof(&mut self, watermark: i64) {
        self.upstream_proof = Some(watermark);
    }

    /// Split parts at `max_len` bytes instead of the frame budget (tests).
    #[must_use]
    pub fn with_part_max_len(mut self, max_len: usize) -> Self {
        self.part_max_len = Some(max_len);
        self
    }

    /// Serve under `limits` instead of the defaults.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Select histories using the owner profile and this stream's admitted
    /// graphs. A grant naming a store-wide shape cannot override graph scope.
    pub fn include_scoped_shapes(
        &mut self,
        scopes: &std::collections::BTreeMap<String, crate::read_authorization::profile::ShapeScope>,
        graphs: &std::collections::BTreeSet<String>,
        named: &std::collections::BTreeSet<String>,
    ) {
        use crate::read_authorization::profile::ShapeScope;
        let mut visible = Vec::new();
        let mut withheld = Vec::new();
        for (name, scope) in scopes {
            match scope {
                ShapeScope::Graph(g) if graphs.contains(g) => visible.push(name),
                ShapeScope::Graph(_) => (),
                ShapeScope::StoreWide if named.contains(name) => visible.push(name),
                ShapeScope::StoreWide => withheld.push(name),
            }
        }
        self.shape_view = Some(shapes::View {
            visible: json!(visible).to_string(),
            withheld: json!(withheld).to_string(),
        });
        self.shapes = true;
    }

    /// Enable store-wide shape history for an authorized relay before polling.
    pub fn include_shapes(&mut self) {
        self.shapes = true;
    }

    /// Read at most `max_txs` new transactions and the coverage they reach.
    /// `nonce` is an unanswered challenge: it is answered if this poll reaches
    /// the head, and returned unanswered (`false`) otherwise. On a relay it is
    /// answered only after [`Self::upstream_proof`]. A poll that adds nothing
    /// sends nothing unless it answers a nonce.
    ///
    /// # Errors
    /// A store error; nothing was sent and the session may be polled again.
    pub fn poll(
        &mut self,
        store: &Store,
        max_txs: usize,
        nonce: Option<[u8; 16]>,
    ) -> Result<(Vec<Frame>, bool)> {
        self.poll_inner(store, max_txs, nonce, None)
    }

    /// Whether this session has already signed coverage at the captured head.
    #[must_use]
    pub fn covered_through(&self, head: i64) -> bool {
        self.coverage.is_some_and(|watermark| watermark >= head)
    }

    /// Poll the selected owner inside its captured publication cut.
    ///
    /// # Errors
    /// Refuses a regressing head or a session requiring unbounded state.
    #[cfg(unix)]
    pub fn poll_owner(
        &mut self,
        read: &crate::store::graph_owner::CapturedRead<'_>,
        max_txs: usize,
        nonce: Option<[u8; 16]>,
    ) -> Result<(Vec<Frame>, bool)> {
        if self.relay
            || self.shapes
            || read.legacy
            || read.published_tx < self.coverage.unwrap_or(self.cursor).max(self.cursor)
            || read.published_tx > read.local_tx
            || read.store.conn.is_autocommit()
        {
            return Err(Error::InvalidValue("invalid replication owner cut".into()));
        }
        self.poll_inner(read.store, max_txs, nonce, Some(read.published_tx))
    }

    fn poll_inner(
        &mut self,
        store: &Store,
        max_txs: usize,
        nonce: Option<[u8; 16]>,
        published: Option<i64>,
    ) -> Result<(Vec<Frame>, bool)> {
        if self.ended {
            return Ok((Vec::new(), false));
        }
        let read = store
            .conn
            .is_autocommit()
            .then(|| store.conn.unchecked_transaction())
            .transpose()?;
        let reason = self.boundary.ended_reason(store)?;
        store.ownership_state()?;
        if let Some(reason) = reason {
            return Ok(self.end_epoch(reason));
        }
        let outcome = if self.relay {
            self.relay_page(store, max_txs.max(1))?
        } else {
            self.source_page(store, max_txs.max(1), published)?
        };
        let mut frames = Vec::new();
        let Page { by_tx, full, head } = match outcome {
            Outcome::Page(page) => page,
            Outcome::EpochEnd => return Ok(self.end_epoch(boundary::EPOCH)),
            Outcome::TooLarge(reason) => {
                self.ended = true;
                frames.push(self.control("tx_too_large", &reason));
                return Ok((frames, false));
            }
        };
        for (tx, records) in by_tx {
            if !self.tx_frames(tx, &records, &mut frames) {
                self.ended = true;
                frames.push(self.control(
                    "tx_too_large",
                    &format!("source tx {tx} has a record larger than a frame"),
                ));
                return Ok((frames, false));
            }
            self.cursor = tx;
        }
        let watermark = if full {
            head.max(self.cursor)
        } else {
            self.cursor
        };
        let proven = !self.relay || self.upstream_proof.is_some_and(|w| watermark >= w);
        let answer = nonce.filter(|_| full && proven);
        if answer.is_some() && self.relay {
            self.upstream_proof = None;
        }
        // A partial fact page cannot attest to the current shape table.
        if self.shapes && !full {
            return Ok((frames, false));
        }
        let held = self.shapes_revision.as_deref();
        let changed = match self
            .shapes
            .then(|| match &self.shape_view {
                Some(view) => view.changed(store, held),
                None => shapes::changed(store, held),
            })
            .transpose()?
        {
            Some(shapes::Change::Oversized) => {
                self.ended = true;
                frames.push(self.control("tx_too_large", "shape history exceeds one frame"));
                return Ok((frames, false));
            }
            Some(shapes::Change::New(snapshot)) => Some(snapshot),
            Some(shapes::Change::Same) | None => None,
        };
        // A scoped view must not announce an unrelated registry write. A
        // challenge still proves the source watermark, including skipped txs.
        let advanced = if self.shape_view.is_some() {
            self.cursor
        } else {
            watermark
        };
        if changed.is_some() || answer.is_some() || self.coverage.is_none_or(|c| advanced > c) {
            let time = crate::applier::map::coverage_time(store, watermark, self.relay)?;
            let frame = self.coverage_frame(watermark, answer, time.as_deref(), changed);
            frames.push(frame);
            if self.ended {
                return Ok((frames, false));
            }
        }
        drop(read);
        Ok((frames, answer.is_some()))
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn source(&self) -> Json {
        json!({"store_id": self.store_id, "log_epoch": self.log_epoch})
    }

    fn session_frame(&self) -> Frame {
        let signature = self.identity.sign(&message(&Signed::Session {
            session: &self.id,
            store_id: &self.store_id,
            log_epoch: &self.log_epoch,
            scope: &self.scope,
            since: self.since,
        }));
        let data = json!({"session": self.id, "frame_seq": 0, "source": self.source(),
                          "scope": self.scope, "since": self.since, "signature": signature});
        Frame {
            event: event::SESSION,
            data: data.to_string(),
        }
    }

    /// One transaction's frames: one `tx` frame, or begin/parts/commit when
    /// it does not fit. `false` when a single record exceeds a part.
    fn tx_frames(&mut self, tx: i64, records: &[Json], out: &mut Vec<Frame>) -> bool {
        let seq = self.seq + 1;
        let body_digest = crate::replicate_wire::records_digest(records);
        let signature = self.transaction_signature(seq, tx, &body_digest, false);
        let data = json!({"session": self.id, "frame_seq": seq, "source": self.source(),
                          "source_tx": tx, "records": records, "signature": signature})
        .to_string();
        if self.part_max_len.is_none() && fits_frame_len(data.len()) {
            self.seq = seq;
            out.push(Frame {
                event: event::TX,
                data,
            });
            return true;
        }
        let builder = match self.part_max_len {
            Some(max_len) => PartBuilder::with_max_len(tx, max_len),
            None => PartBuilder::new(tx),
        };
        let mut builder = builder.in_session(&self.id, seq + 1);
        let mut parts = Vec::new();
        for record in records {
            match builder.push(record) {
                Ok(closed) => parts.extend(closed),
                Err(RecordTooLarge) => return false,
            }
        }
        let (last, summary) = builder.finish();
        parts.extend(last);
        let begin = self.next_seq();
        out.push(Frame {
            event: event::TX_BEGIN,
            data: json!({"session": self.id, "frame_seq": begin, "source_tx": tx,
                         "parts": summary.parts, "records": summary.records,
                         "digest": summary.digest, "since": self.since})
            .to_string(),
        });
        for part in parts {
            self.next_seq();
            out.push(Frame {
                event: event::TX_PART,
                data: part,
            });
        }
        let commit = self.next_seq();
        let signature = self.transaction_signature(commit, tx, &summary.digest, true);
        out.push(Frame {
            event: event::TX_COMMIT,
            data: json!({"session": self.id, "frame_seq": commit, "source_tx": tx,
                         "digest": summary.digest, "since": self.since,
                         "source": self.source(), "signature": signature})
            .to_string(),
        });
        true
    }

    fn transaction_signature(
        &self,
        frame_seq: u64,
        source_tx: i64,
        digest: &str,
        chunked: bool,
    ) -> String {
        self.identity.sign(&message(&Signed::Transaction {
            session: &self.id,
            store_id: &self.store_id,
            log_epoch: &self.log_epoch,
            scope: &self.scope,
            frame_seq,
            source_tx,
            digest,
            chunked,
        }))
    }

    fn coverage_frame(
        &mut self,
        watermark: i64,
        nonce: Option<[u8; 16]>,
        time: Option<&str>,
        changed: Option<shapes::Snapshot>,
    ) -> Frame {
        let seq = self.seq + 1;
        let nonce_hex = nonce.map_or_else(Default::default, hex::encode);
        let signature = self.identity.sign(&message(&Signed::Coverage {
            session: &self.id,
            store_id: &self.store_id,
            log_epoch: &self.log_epoch,
            scope: &self.scope,
            frame_seq: seq,
            watermark,
            nonce: &nonce_hex,
        }));
        let time_signature = time.map(|t| {
            self.identity
                .sign(&crate::replicate_wire::time_message(&signature, t))
        });
        let nonce = if nonce_hex.is_empty() {
            Json::Null
        } else {
            json!(nonce_hex)
        };
        let mut data = json!({"session": self.id, "frame_seq": seq, "source": self.source(),
                         "watermark": watermark, "nonce": nonce, "signature": signature,
                         "source_time": time, "time_signature": time_signature});
        if let Some(snapshot) = &changed {
            self.shapes_revision = Some(snapshot.revision.clone());
        }
        if let Some(revision) = &self.shapes_revision {
            shapes::attach(&mut data, &self.identity, revision, changed);
        }
        let data = data.to_string();
        // Escaping and the signed envelope can still exceed the raw budget.
        // A refusal takes the same sequence slot as the unsent coverage.
        if !fits_frame_len(data.len()) {
            self.ended = true;
            return self.control("tx_too_large", "shape history exceeds one frame");
        }
        self.seq = seq;
        self.coverage = Some(watermark);
        Frame {
            event: event::COVERAGE,
            data,
        }
    }

    fn control(&mut self, kind: &str, reason: &str) -> Frame {
        let seq = self.next_seq();
        let signature = self.identity.sign(&message(&Signed::Control {
            session: &self.id,
            store_id: &self.store_id,
            log_epoch: &self.log_epoch,
            scope: &self.scope,
            frame_seq: seq,
            kind,
            reason,
        }));
        Frame {
            event: event::CONTROL,
            data: json!({"session": self.id, "frame_seq": seq, "source": self.source(),
                         "kind": kind, "reason": reason, "signature": signature})
            .to_string(),
        }
    }
}

/// What one poll read: a page, or the reason the session ends.
enum Outcome {
    Page(Page),
    EpochEnd,
    TooLarge(String),
}

/// One page of whole source transactions, and whether it reached the head.
struct Page {
    by_tx: BTreeMap<i64, Vec<Json>>,
    full: bool,
    /// The coverage the page may claim when it is full.
    head: i64,
}

fn refused(message: &str) -> CutError {
    CutError::Refused(Error::InvalidValue(message.into()))
}

#[path = "replicate_source_relay.rs"]
mod relay;

#[cfg(test)]
#[path = "replicate_source_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "replicate_source_limits_tests.rs"]
mod limits_tests;

#[cfg(test)]
#[path = "replicate_source_ownership_tests.rs"]
mod ownership_tests;

#[cfg(test)]
#[path = "replicate_page_tests.rs"]
mod page_tests;
