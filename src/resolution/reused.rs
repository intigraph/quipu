//! Nodes written to an IRI the graph already holds.
//!
//! Resolution asks whether a node is about to mint a second identity for an
//! entity that exists under another IRI. A node whose own IRI already carries
//! current facts mints nothing: it is that entity, and its write updates it.
//! Strict adjudication already exempts such a node for the same reason.
//!
//! Embedding it, ranking it against every stored vector, scoring its name
//! against every label and reading its `distinctFrom` records cannot change
//! that answer, and on the GitHub ingress path that work was most of a
//! delivery's reader preparation: every event re-sends the pull request, issue
//! or run it is about. So such a node skips the search and reports the one
//! candidate it is certain of, itself, as `exact_iri`.
use super::{EntityCandidate, id_list};
use crate::{Result, Store};

/// How a reused node's hint names its match.
pub(super) const MATCHED_ON: &str = "exact_iri";

/// Whether `iri` is the subject of a current asserted fact in any layer.
///
/// # Errors
/// Propagates store failures.
pub(super) fn present(store: &Store, iri: &str) -> Result<bool> {
    let ids = store.lookup_all(iri)?;
    if ids.is_empty() {
        return Ok(false);
    }
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM {} WHERE e IN ({}) AND op = 1 AND valid_to IS NULL)",
        store.facts_source(),
        id_list(&ids)
    );
    Ok(store.conn.query_row(&sql, [], |row| row.get(0))?)
}

/// The hint a reused node carries: the entity it already is.
pub(super) fn exact(iri: &str) -> EntityCandidate {
    EntityCandidate {
        iri: iri.to_owned(),
        score: 1.0,
        matched_on: MATCHED_ON.to_owned(),
    }
}
