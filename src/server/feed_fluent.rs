//! The fluent-value feed (docs/design/stream-filters.md §6): one fluent's
//! projected current value, sent as a `quipu.fluent` frame
//! `{fluent, value, tx}` only at a transaction that changed it.
//!
//! The subscription is the change feed's cursor (`feed_stream::Cursor`), so it
//! keeps that cursor's contract: per-graph admission and a grant recheck before
//! every frame (`feed_gate`), an id that is the transaction it acknowledges,
//! and resume from the last applied id with nothing lost and nothing repeated.
//! The value after a transaction is the projection of the observations
//! committed through it (`Store::fluent_changes`), so it is the same however
//! the walk is split across reads and reconnects.
//!
//! It waits on the shared reader (`feed_hub`): a commit wakes it, and the ring
//! answers whether that commit wrote to the subscription's graph. A commit to
//! another graph costs no store read; only one to its own graph reads the
//! fluent's registry and log again.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tokio::sync::watch;

use super::{Cursor, FeedFrame, SharedStore, blocking, feed_hub::Hub, validate_frame};

/// Input transactions per page of a snapshot.
const BUDGET: usize = 256;

pub(crate) struct FluentFeed {
    iri: String,
    /// The subscription graph as change records label it.
    label: String,
    hub: Arc<Hub>,
    head: watch::Receiver<i64>,
    /// Every transaction through here has been examined.
    scanned: i64,
    wait: bool,
    replay: Option<Box<quipu::fluent::transport::FluentReplay>>,
}

impl FluentFeed {
    pub(crate) fn new(store: &SharedStore, graph: &str, iri: &str) -> Self {
        let hub = Hub::of(store);
        let mut head = hub.watch();
        head.borrow_and_update();
        let label = if graph == quipu::schema::ROOT_GRAPH_IRI {
            "ROOT"
        } else {
            graph
        };
        Self {
            iri: iri.to_string(),
            label: label.to_string(),
            hub,
            head,
            scanned: 0,
            wait: false,
            replay: None,
        }
    }
}

impl Cursor {
    /// The next `quipu.fluent` frame, or the error that ends the subscription.
    pub(super) async fn next_fluent(&mut self) -> Option<FeedFrame> {
        let graph = self.params.graph.clone()?;
        loop {
            let feed = self.fluent.as_mut()?;
            if feed.wait {
                let _ = tokio::time::timeout(Duration::from_secs(3600), feed.head.changed()).await;
                feed.head.borrow_and_update();
            }
            let from = self.offset.max(feed.scanned);
            // Only a completed store read validates the graph and IRI.
            // Never skip admission or an unfinished snapshot via the ring.
            if feed.wait
                && let Some((false, head)) = feed.hub.touches(&feed.label, from)
            {
                feed.scanned = feed.scanned.max(head);
                continue;
            }
            feed.wait = false;
            let replay = feed.replay.take();
            let hub = feed.hub.clone();
            let store = self.store.clone();
            let fluent = feed.iri.clone();
            let graph = graph.clone();
            let read = blocking(move || {
                let page = || -> quipu::Result<_> {
                    let mut replay = match replay {
                        Some(replay) => replay,
                        None => {
                            hub.fluent_reads.fetch_add(1, Ordering::Relaxed);
                            Box::new(store.read().fluent_replay(&graph, &fluent, from)?)
                        }
                    };
                    let walked = replay.page(BUDGET)?;
                    Ok((walked, replay))
                };
                Ok(page())
            })
            .await;
            let (walked, replay) = match read {
                Ok(Ok(page)) => page,
                Ok(Err(error)) => {
                    self.terminal = true;
                    return Some(FeedFrame::error(&format!("fluent read refused: {error}")));
                }
                Err(_) => {
                    self.terminal = true;
                    return Some(FeedFrame::error(
                        "feed read unavailable; reconnect from last applied cursor",
                    ));
                }
            };
            feed.scanned = feed.scanned.max(walked.scanned);
            feed.replay = (!walked.complete).then_some(replay);
            feed.wait = walked.complete;
            for (tx, value) in walked.changes {
                let data = json!({"fluent": feed.iri, "value": value, "tx": tx}).to_string();
                if validate_frame(self.offset, tx, &data).is_err() {
                    self.terminal = true;
                    self.pending.push_back(FeedFrame::error(
                        "fluent value exceeds frame budget; cursor not acknowledged",
                    ));
                    break;
                }
                self.offset = tx;
                self.pending.push_back(FeedFrame {
                    event: "quipu.fluent",
                    id: Some(tx),
                    data,
                });
            }
            if let Some(frame) = self.pending.pop_front() {
                return Some(frame);
            }
        }
    }
}

#[cfg(test)]
#[path = "feed_fluent_tests.rs"]
mod tests;
