//! A durable fence can change without advancing the legacy log epoch.
use super::{CutError, Result, Session, Store, refused};
use std::sync::Arc;

const MOVED: &str = "a replication graph moved to another owner; this stream no longer covers it";
pub(super) const EPOCH: &str = "the source log epoch changed";

/// The local log and exact graph set backing a stream, including context.
/// A relay's local epoch is distinct from the upstream epoch on the wire.
#[derive(Clone)]
pub struct Boundary {
    epoch: String,
    graphs: Arc<[String]>,
}

impl Boundary {
    pub(super) fn open(
        store: &Store,
        epoch: String,
        scope: &[String],
        context: &[String],
    ) -> std::result::Result<Self, CutError> {
        let graphs: Arc<[String]> = scope.iter().chain(context).cloned().collect();
        if store.any_routed_graph_fenced(&graphs)? {
            return Err(refused(MOVED));
        }
        Ok(Self { epoch, graphs })
    }

    /// Check before admitting a challenge or releasing queued coverage.
    /// Polls repeat this check inside the transaction that reads the head.
    ///
    /// # Errors
    /// Returns the store error if the boundary cannot be established.
    pub fn ended_reason(&self, store: &Store) -> Result<Option<&'static str>> {
        if store.log_epoch()? != self.epoch {
            return Ok(Some(EPOCH));
        }
        Ok(store
            .any_routed_graph_fenced(&self.graphs)?
            .then_some(MOVED))
    }
}

impl Session {
    /// Local coverage boundary for transport checks outside the producer.
    #[must_use]
    pub fn boundary(&self) -> Boundary {
        self.boundary.clone()
    }

    pub(super) fn end_epoch(&mut self, reason: &str) -> (Vec<super::Frame>, bool) {
        self.ended = true;
        (vec![self.control("epoch_end", reason)], false)
    }
}
