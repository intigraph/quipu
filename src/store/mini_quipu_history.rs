//! History stays at home (docs/design/per-agent-seeds-mini-live.md, rule 2).
//!
//! A mini holds the ACTIVE state of each member at its cut, plus its own
//! local edits after the cut. It cannot answer what was true before the cut,
//! nor a valid-time question about any instant: the closed intervals that
//! answer those were never copied. Such a read is routed to home when the
//! caller supplies the home store, and otherwise refuses with the typed
//! `history-at-home` reason naming the home route. It never answers from the
//! partial local copy.
use super::{MiniQuipu, classified};
use crate::{Result, Store, mini_quipu_refusal::Refusal, schema::ROOT_GRAPH_IRI, store::AsOf};
use serde::Serialize;

/// Where a mini sends a read it cannot answer: the home lineage and the
/// home transaction the mini was cut at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HomeRoute {
    /// Home store lineage.
    pub store_id: String,
    /// Home change-log epoch.
    pub log_epoch: String,
    /// The home transaction the mini's active state was copied at.
    pub cut: i64,
}

/// One row of a member read, in a store-independent form.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct MemberRow {
    /// Canonical N-Triples statement.
    pub triple: String,
    /// Start of the valid interval.
    pub valid_from: String,
    /// End of the valid interval, when closed.
    pub valid_to: Option<String>,
}

/// A read answer and the store that answered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered<T> {
    /// Answered by the mini from its active state or its own local edits.
    Local(T),
    /// Routed to home and answered there, as of the mini's cut.
    Home(T),
}

impl MiniQuipu {
    /// The home route for reads this mini refuses.
    pub fn home_route(&self) -> HomeRoute {
        HomeRoute {
            store_id: self.entry.base.store_id.clone(),
            log_epoch: self.entry.base.log_epoch.clone(),
            cut: self.entry.base.local_tx,
        }
    }

    /// The local transaction that holds the cut: the last materializing
    /// transaction. Local positions before it have no meaning on a mini.
    pub fn cut_position(&self) -> Result<i64> {
        let source = format!("mini-quipu:{}", self.entry.name);
        let position: Option<i64> = self.store.conn.query_row(
            "SELECT max(id) FROM transactions WHERE source = ?1",
            [&source],
            |r| r.get(0),
        )?;
        position.ok_or_else(|| {
            classified(
                Refusal::WrongOwner,
                "the file carries no materializing transaction",
            )
        })
    }

    /// Admit a read on this mini, or refuse it as history. Current-state
    /// reads and transaction positions at or after the cut are admitted. A
    /// position before the cut, or any valid-time (`valid_at`) read, refuses
    /// with `history-at-home`, naming the home route.
    pub fn admit_read(&self, as_of: &AsOf) -> Result<()> {
        let before_cut = match as_of.tx {
            Some(tx) => tx < self.cut_position()?,
            None => false,
        };
        if before_cut || as_of.valid_at.is_some() {
            return Err(self.history_refusal());
        }
        Ok(())
    }

    /// Read one member at `as_of`. An admitted read is answered locally. A
    /// history read is routed to `home` when one is supplied, answered there
    /// as of the mini's cut so it never mixes in home changes the mini has not
    /// seen. Without a home it refuses with `history-at-home`.
    ///
    /// A local position before the cut has no home meaning, so it refuses
    /// even with a home; ask home with a home position instead. A `home`
    /// that is not this mini's home lineage refuses `wrong-owner`.
    pub fn member_rows_as_of(
        &self,
        graph: &str,
        as_of: &AsOf,
        home: Option<&Store>,
    ) -> Result<Answered<Vec<MemberRow>>> {
        let member = self.entry.writable.iter().any(|w| w == graph)
            || self.entry.references.iter().any(|r| r.iri == graph);
        if !member {
            return Err(classified(
                Refusal::MembershipMismatch,
                "the graph is not a member of this mini-Quipu",
            ));
        }
        if self.admit_read(as_of).is_ok() {
            return Ok(Answered::Local(rows(&self.store, graph, as_of)?));
        }
        let (Some(home), None) = (home, as_of.tx) else {
            return Err(self.history_refusal());
        };
        let route = self.home_route();
        if home.store_id()? != route.store_id || home.log_epoch()? != route.log_epoch {
            return Err(classified(
                Refusal::WrongOwner,
                "the supplied home is not this mini-Quipu's home lineage",
            ));
        }
        let at_cut = AsOf {
            tx: Some(route.cut),
            valid_at: as_of.valid_at.clone(),
        };
        Ok(Answered::Home(rows(home, graph, &at_cut)?))
    }

    fn history_refusal(&self) -> crate::Error {
        let route = self.home_route();
        Refusal::HistoryAtHome.error(format!(
            "mini-quipu read refused (history-at-home): this mini holds only the active \
             state at its cut; answer history, as-of and audit reads at home \
             (store {}, epoch {}, cut tx {})",
            route.store_id, route.log_epoch, route.cut
        ))
    }
}

fn rows(store: &Store, graph: &str, as_of: &AsOf) -> Result<Vec<MemberRow>> {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        match store.committed_graph_id(graph)? {
            Some(g) => g,
            None => return Ok(Vec::new()),
        }
    };
    // With no position at all, `facts_as_of_in_graph` returns every assertion
    // ever made; a current read is the open intervals only.
    let facts = if as_of.tx.is_none() && as_of.valid_at.is_none() {
        store.current_facts_in_graph(g)?
    } else {
        store.facts_as_of_in_graph(as_of, g)?
    };
    let mut out = facts
        .into_iter()
        .map(|fact| {
            Ok(MemberRow {
                triple: crate::changeset_store::fact_statement(store, &fact, None)?.triple,
                valid_from: fact.valid_from,
                valid_to: fact.valid_to,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    out.sort();
    Ok(out)
}

#[cfg(test)]
#[path = "mini_quipu_history_tests.rs"]
mod tests;
