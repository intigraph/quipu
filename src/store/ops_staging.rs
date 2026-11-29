//! Ordinary and mapping staging entry points retain mapping-only tx reuse.

use super::{Datum, Staged, Store};
use crate::Result;

/// Private caller intent; a source string never grants shared-tx access.
#[derive(Clone, Copy)]
pub(in crate::store) enum SharedTransaction {
    Mapping(i64),
    AtomicGraphs(i64),
}

impl Store {
    /// Stage a transaction's rows into the open `quipu_transact` savepoint, then
    /// run the write-time policy guard against the pending post-state. Returns
    /// the tx id (and, under `reactive-reasoner`, the written datum indices) on
    /// success; any `Err` (including a policy denial) leaves the savepoint open
    /// for the caller to roll back.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn stage_and_guard(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
    ) -> Result<Staged> {
        self.stage_and_guard_in_transaction(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            None,
        )
    }

    /// The C1 writer has already allocated its one transaction under an
    /// independent SQLite writer reservation. Reuse only that exact current
    /// transaction; this is not a public historical-tx insertion primitive.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn stage_and_guard_in_transaction(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        existing_tx: Option<i64>,
    ) -> Result<Staged> {
        self.stage_and_guard_window(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            None,
            existing_tx.map(SharedTransaction::Mapping),
            None,
        )
    }
}
