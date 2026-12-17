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
//!
//! "Already holds" is asked only of the write's own dataset: ROOT, which every
//! reader sees, and the graph the write lands in — the pair a write reads
//! referenced types from by default. Facts in any other named graph, or in an
//! attached layer, do not count. The `exact_iri` hint is visible to the
//! writer, so counting them would disclose that an IRI exists in a graph the
//! writer did not select; such a node is resolved in full, as a new one is.
use super::{EntityCandidate, id_list};
use crate::{Result, Store};

/// How a reused node's hint names its match.
pub(super) const MATCHED_ON: &str = "exact_iri";

/// The graphs a write into `graph` (an IRI; absent or blank = ROOT) may find a
/// reused subject in: ROOT and that graph. A graph not yet interned holds no
/// facts, so only ROOT is asked.
///
/// # Errors
/// Propagates store failures.
pub(super) fn scope(store: &Store, graph: Option<&str>) -> Result<Vec<i64>> {
    let mut graphs = vec![crate::schema::ROOT_GRAPH];
    if let Some(iri) = graph.filter(|g| !g.trim().is_empty())
        && let Some(id) = store.lookup(iri)?
        && id != crate::schema::ROOT_GRAPH
    {
        graphs.push(id);
    }
    Ok(graphs)
}

/// Whether `iri` is the subject of a current asserted fact in one of `graphs`
/// of the local store.
///
/// # Errors
/// Propagates store failures.
pub(super) fn present(store: &Store, iri: &str, graphs: &[i64]) -> Result<bool> {
    if graphs.is_empty() {
        return Ok(false);
    }
    let Some(id) = store.lookup(iri)? else {
        return Ok(false);
    };
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM main.facts WHERE e = ?1 AND g IN ({}) \
         AND op = 1 AND valid_to IS NULL)",
        id_list(graphs)
    );
    Ok(store.conn.query_row(&sql, [id], |row| row.get(0))?)
}

/// The hint a reused node carries: the entity it already is.
pub(super) fn exact(iri: &str) -> EntityCandidate {
    EntityCandidate {
        iri: iri.to_owned(),
        score: 1.0,
        matched_on: MATCHED_ON.to_owned(),
    }
}
