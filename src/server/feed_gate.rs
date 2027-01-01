//! Per-graph authorization on feed subscriptions: no stream returns facts
//! from a graph its caller cannot read.
//!
//! A central reader (open reads, the shared bearer, a named crew bearer) reads
//! every graph, so its subscriptions are unchanged. A graph-scoped caller is
//! authorized per graph against the owner read policy, with the same grant and
//! recheck as the replication stream (`ReadOperation::Replicate`: a
//! subscription is a standing copy of its scope):
//!
//! - at subscribe time, it must name exactly one `graph`, and hold a live
//!   grant for it. A subscription without `graph` would read every graph (the
//!   change stream) or ROOT (the event stream), so it is refused;
//! - before every frame it is about to deliver, the grant is rechecked. A
//!   revoked, expired or re-keyed grant ends the subscription with a
//!   `quipu.error` instead of that frame, and the cursor stays at the last
//!   delivered id, so a re-authorized consumer resumes without loss.
//!
//! The graph filter itself keeps every record in the named graph: the hub's
//! ring filter and the store's catch-up page both select by graph.

use super::{Cursor, FeedFrame};
use crate::auth::replication_access::Scope;

/// A graph-scoped subscription that names no graph.
pub(crate) const UNSCOPED: &str = "subscription denied: a graph-scoped caller must name one graph";
/// A graph-scoped subscription to a graph the caller holds no grant for.
pub(crate) const DENIED: &str = "subscription denied";
/// The grant lapsed while the subscription was open.
pub(crate) const REVOKED: &str =
    "subscription authorization revoked; reconnect from last applied cursor";

impl Cursor {
    /// Admit this subscription for `scope` before its first frame.
    pub(crate) async fn authorize(&mut self, scope: &Scope) -> Result<(), &'static str> {
        if !scope.is_scoped() {
            return Ok(());
        }
        let Some(graph) = self.params.graph.clone() else {
            return Err(UNSCOPED);
        };
        // A replication cut may explicitly include ROOT. Feeds never may.
        if matches!(graph.as_str(), "ROOT" | quipu::schema::ROOT_GRAPH_IRI) {
            return Err(DENIED);
        }
        let access = scope.admit(&[graph], &[]).await.ok_or(DENIED)?;
        self.gate = Some(access);
        Ok(())
    }

    /// The next frame for this subscription, transport-independent; `None`
    /// once it has ended (after its last error frame). A gated subscription's
    /// grant is rechecked before each frame leaves.
    pub(crate) async fn next_frame(&mut self) -> Option<FeedFrame> {
        let frame = self.next_ungated().await?;
        if let Some(gate) = &self.gate
            && !gate.allowed().await
        {
            self.terminal = true;
            self.pending.clear();
            self.oversized = None;
            self.offset = self.delivered;
            return Some(FeedFrame::error(REVOKED));
        }
        if let Some(id) = frame.id {
            self.delivered = id;
        }
        Some(frame)
    }
}

#[cfg(test)]
#[path = "feed_gate_tests.rs"]
pub(super) mod tests;
