//! The change feed's shared reader (docs/design/event-push.md §2).
//!
//! Before the hub, every `/changes/stream` connection woke on every commit,
//! crossed the writer barrier and read its own page: N followers cost N store
//! reads per transaction. The hub reads each new transaction ONCE, unfiltered,
//! into a bounded in-memory ring, and every subscriber builds its own page from
//! the ring in memory: its graph filter, its own `since`, the records renumbered
//! exactly as a filtered store read numbers them. A subscriber does no store
//! read while it is served from the ring. Opt-in progress users share one
//! 60-second snapshot observation; ordinary idle streams retain hourly reconcile.
//!
//! The ring covers every transaction in `(floor, head]`. A subscriber behind
//! the floor (a new one resuming from an old cursor, or one that fell behind a
//! trim) is answered `CatchUp` and pages the store itself, exactly as before the
//! hub, until it reaches the ring. When the store's identity or log epoch
//! changes (a freeze or thaw re-mints it), the ring is emptied, so nobody is
//! served a page of the old history from memory.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
// The progress tests glob-import this module and use it.
#[cfg(test)]
use std::time::Duration;

use quipu::store::changes::member::MemberSpec;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::SharedStore;

#[path = "feed_hub_read.rs"]
mod read;
use read::read_loop;

/// Transactions read per store page.
const PAGE_TXS: usize = 64;
/// Bytes of records the ring holds before it trims its oldest transactions.
const RING_BYTES: usize = 64 * 1024 * 1024;
/// Distinct `member` conditions the hub evaluates per commit (aegis-n0wc.3).
pub(crate) const MAX_MEMBER_CONDITIONS: usize = 64;

/// The `(graph, entity)` labels, as change records carry them, whose subject
/// satisfies one `member` condition in that graph before or after a
/// transaction.
type Members = HashSet<(String, String)>;

/// One transaction as the hub read it: every record, in every graph.
struct Entry {
    tx: i64,
    records: Arc<Vec<Value>>,
    watermark_tx: i64,
    watermark_timestamp: Option<String>,
    bytes: usize,
    /// Membership per `member` condition live when this entry was read. A
    /// condition registered later is absent: its subscribers catch up from
    /// the store over this entry, which computes the same membership.
    member: HashMap<MemberSpec, Members>,
}

struct Ring {
    boundaries: Vec<quipu::store::member_boundary::MemberMigrationBoundary>,
    /// False until the reader's first read: every subscriber catches up.
    ready: bool,
    floor: i64,
    head: i64,
    source: Value,
    observed_at: Option<f64>,
    entries: VecDeque<Entry>,
    bytes: usize,
}

/// What the hub can do for a subscriber at its cursor.
pub(crate) enum Serve {
    /// A durable migration boundary invalidates this subscriber's cursor.
    Refused(Value),
    /// The next page, built from the ring.
    Page(Value),
    /// Nothing in scope after the cursor yet; wait for the head to move.
    Wait,
    /// The cursor is behind the ring: page the store directly.
    CatchUp,
}

pub(crate) struct Hub {
    ring: Mutex<Ring>,
    head: watch::Sender<i64>,
    /// Change pages read by the hub, for the one-read-per-transaction control.
    pub(crate) reads: AtomicU64,
    /// Store pages read by attached subscribers catching up on their own.
    pub(crate) catchup_reads: AtomicU64,
    /// Membership reads made by the hub, for the per-condition cost control.
    pub(crate) member_reads: AtomicU64,
    /// Store reads made by fluent subscriptions, for the fan-out control.
    pub(crate) fluent_reads: AtomicU64,
    /// Live `member` conditions and how many subscriptions hold each.
    members: Mutex<HashMap<MemberSpec, usize>>,
    progress_users: AtomicU64,
    progress_wake: tokio::sync::Notify,
    pub(crate) observations: AtomicU64,
}

/// One subscription's hold on a `member` condition: the hub evaluates the
/// condition on every commit while any lease on it lives, and stops when the
/// last is dropped (the subscription's cursor owns it, so an ended or aborted
/// subscription releases it).
pub(crate) struct MemberLease {
    hub: Arc<Hub>,
    pub(crate) spec: MemberSpec,
}

impl Drop for MemberLease {
    fn drop(&mut self) {
        if let Ok(mut members) = self.hub.members.lock()
            && let Some(count) = members.get_mut(&self.spec)
        {
            *count -= 1;
            if *count == 0 {
                members.remove(&self.spec);
            }
        }
    }
}

pub(crate) struct ProgressLease(Arc<Hub>);
impl Drop for ProgressLease {
    fn drop(&mut self) {
        self.0.progress_users.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Hub {
    /// The store's hub, started on first use.
    pub(crate) fn of(store: &SharedStore) -> Arc<Self> {
        store
            .changes_hub
            .get_or_init(|| {
                let hub = Arc::new(Self {
                    ring: Mutex::new(Ring {
                        boundaries: Vec::new(),
                        ready: false,
                        floor: 0,
                        head: 0,
                        source: Value::Null,
                        observed_at: None,
                        entries: VecDeque::new(),
                        bytes: 0,
                    }),
                    head: watch::channel(0).0,
                    reads: AtomicU64::new(0),
                    catchup_reads: AtomicU64::new(0),
                    member_reads: AtomicU64::new(0),
                    fluent_reads: AtomicU64::new(0),
                    members: Mutex::new(HashMap::new()),
                    progress_users: AtomicU64::new(0),
                    progress_wake: tokio::sync::Notify::new(),
                    observations: AtomicU64::new(0),
                });
                tokio::spawn(read_loop(Arc::downgrade(store), hub.clone()));
                hub
            })
            .clone()
    }

    /// Progress observations are shared across all opted-in subscriptions.
    pub(crate) fn progress_lease(self: &Arc<Self>) -> ProgressLease {
        if self.progress_users.fetch_add(1, Ordering::Relaxed) == 0 {
            self.progress_wake.notify_one();
        }
        ProgressLease(self.clone())
    }

    /// Only a fully scanned fresh snapshot can attest an empty interval.
    pub(crate) fn progress(&self, scanned: i64, source: &Value) -> Option<(i64, f64)> {
        let ring = self.ring.lock().ok()?;
        if !ring.ready || ring.source != *source || scanned < ring.head || scanned < ring.floor {
            return None;
        }
        Some((ring.head, ring.observed_at?))
    }

    /// Hold `spec` for one subscription, or refuse when the hub already
    /// evaluates [`MAX_MEMBER_CONDITIONS`] other conditions.
    pub(crate) fn lease_member(self: &Arc<Self>, spec: MemberSpec) -> Result<MemberLease, String> {
        let mut members = self
            .members
            .lock()
            .map_err(|_| "member conditions unavailable".to_string())?;
        let full = members.len() >= MAX_MEMBER_CONDITIONS;
        match members.get_mut(&spec) {
            Some(count) => *count += 1,
            None if full => {
                return Err(format!(
                    "member condition capacity exhausted: the server evaluates at most \
                     {MAX_MEMBER_CONDITIONS} distinct member conditions; retry later"
                ));
            }
            None => {
                members.insert(spec.clone(), 1);
            }
        }
        Ok(MemberLease {
            hub: self.clone(),
            spec,
        })
    }

    /// The live `member` conditions.
    fn member_specs(&self) -> Vec<MemberSpec> {
        self.members
            .lock()
            .map_or_else(|_| Vec::new(), |m| m.keys().cloned().collect())
    }

    /// A receiver that changes whenever the ring's head moves.
    pub(crate) fn watch(&self) -> watch::Receiver<i64> {
        self.head.subscribe()
    }

    /// Whether any transaction in the ring after `after` wrote to `graph`
    /// (a change record's graph label: `ROOT` for the root graph), with the
    /// ring's head; `None` when the ring cannot tell (not yet read, or `after`
    /// is behind its floor), so the caller reads the store instead.
    pub(crate) fn touches(&self, graph: &str, after: i64) -> Option<(bool, i64)> {
        let ring = self.ring.lock().ok()?;
        if !ring.ready || after < ring.floor {
            return None;
        }
        let touched = ring
            .entries
            .iter()
            .filter(|e| e.tx > after)
            .any(|e| e.records.iter().any(|r| r["graph"].as_str() == Some(graph)));
        Some((touched, ring.head))
    }

    /// The next page for a subscriber at `cursor` with an optional graph IRI.
    /// `scanned` is how far this subscriber has already searched the ring for
    /// its graph, so transactions of other graphs never push it into catch-up.
    #[cfg(test)]
    pub(crate) fn serve(&self, cursor: i64, graph: Option<&str>, scanned: &mut i64) -> Serve {
        self.serve_filtered(
            cursor,
            &RecordFilter {
                graph,
                ..RecordFilter::default()
            },
            scanned,
        )
    }

    /// [`Hub::serve`] with a full [`RecordFilter`] (aegis-n0wc.3).
    pub(crate) fn serve_filtered(
        &self,
        cursor: i64,
        filter: &RecordFilter<'_>,
        scanned: &mut i64,
    ) -> Serve {
        let Ok(ring) = self.ring.lock() else {
            return Serve::CatchUp;
        };
        let from = cursor.max(*scanned);
        if !ring.ready || from < ring.floor {
            return Serve::CatchUp;
        }
        let graphs = filter.graph.map(|g| [g]);
        if let Err(quipu::Error::MemberMigrationBoundary {
            boundary,
            all_graphs,
        }) = quipu::store::member_boundary::check_boundaries(
            &ring.boundaries,
            cursor,
            ring.head,
            graphs.as_ref().map(<[&str; 1]>::as_slice),
        ) {
            return Serve::Refused(boundary.refusal(all_graphs));
        }
        for entry in ring.entries.iter().filter(|e| e.tx > from) {
            let records: Vec<Value> = if filter.is_unfiltered() {
                entry.records.as_ref().clone()
            } else {
                let mut kept: Vec<&Value> =
                    entry.records.iter().filter(|r| filter.matches(r)).collect();
                if let Some(spec) = filter.member
                    && !kept.is_empty()
                {
                    // Membership is evaluated in each record's own graph:
                    // with `graph` set, every kept record is in it.
                    let Some(members) = entry.member.get(spec) else {
                        return Serve::CatchUp;
                    };
                    kept.retain(|r| {
                        let label = |key: &str| r[key].as_str().unwrap_or_default().to_string();
                        members.contains(&(label("graph"), label("entity")))
                    });
                }
                kept.into_iter()
                    .enumerate()
                    .map(|(sequence, r)| {
                        let mut r = r.clone();
                        r["sequence"] = json!(sequence);
                        r
                    })
                    .collect()
            };
            if records.is_empty() {
                continue;
            }
            return Serve::Page(json!({
                "records": records,
                "since": cursor,
                "next_tx": entry.tx,
                "watermark_tx": entry.watermark_tx,
                "watermark_timestamp": entry.watermark_timestamp,
                "capture": "old_and_new_values",
                "source": ring.source,
            }));
        }
        *scanned = ring.head;
        Serve::Wait
    }
}

/// Which records of a transaction one change subscriber receives: all of
/// graph, predicates, subjects and membership that are set must match
/// (aegis-n0wc.3). The store's catch-up page applies the same filter (graph,
/// predicates and subjects in SQL, membership with the same store helper the
/// hub uses), so a ring page and a store page stay equal.
#[derive(Debug, Default)]
pub(crate) struct RecordFilter<'a> {
    pub(crate) graph: Option<&'a str>,
    pub(crate) predicates: Option<HashSet<&'a str>>,
    pub(crate) subjects: Option<HashSet<&'a str>>,
    /// A `member` condition the subscription holds a [`MemberLease`] on.
    pub(crate) member: Option<&'a MemberSpec>,
}

impl RecordFilter<'_> {
    fn is_unfiltered(&self) -> bool {
        self.graph.is_none()
            && self.predicates.is_none()
            && self.subjects.is_none()
            && self.member.is_none()
    }

    fn matches(&self, record: &Value) -> bool {
        let field_in = |key: &str, set: &Option<HashSet<&str>>| {
            set.as_ref()
                .is_none_or(|set| record[key].as_str().is_some_and(|v| set.contains(v)))
        };
        self.graph
            .is_none_or(|iri| record["graph"].as_str() == Some(iri))
            && field_in("attribute", &self.predicates)
            && field_in("entity", &self.subjects)
    }
}

#[cfg(test)]
#[path = "feed_hub_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "feed_member_tests.rs"]
mod member_tests;

#[cfg(test)]
#[path = "feed_progress_tests.rs"]
mod progress_tests;
