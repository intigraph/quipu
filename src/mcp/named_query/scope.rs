//! The graph scope a named query is answered from.
//!
//! An explicit `graph` is BOUND, never merely subtracted: it replaces a stored
//! query's dataset default with the graph (or dataset) the caller named. A
//! selection that cannot be bound is refused by name; nothing here falls back
//! to ROOT or to every graph.
use serde_json::Value as JsonValue;

use crate::error::{Error, Result};
use crate::sparql::{GraphScope, TemporalContext};
use crate::store::Store;

/// Scope selectors other read tools accept that `quipu_ask` does not.
/// Ignoring one would answer from a scope the caller did not ask for.
const UNSUPPORTED: &[&str] = &["graphs", "fork", "include_kinds"];

/// Resolve the request's scope.
///
/// - `graph` omitted (or `null`): the stored query's dataset when it has one,
///   otherwise ROOT.
/// - `graph` set: ROOT's IRI, a dataset name, or a registered named graph.
///   Anything else is refused.
pub(super) fn resolve(
    store: &Store,
    input: &JsonValue,
    stored_dataset: Option<&str>,
) -> Result<TemporalContext> {
    for key in UNSUPPORTED {
        if input.get(*key).is_some_and(|v| !v.is_null()) {
            return Err(Error::InvalidValue(format!(
                "quipu_ask does not support '{key}'; pass 'graph' with one graph or dataset IRI"
            )));
        }
    }
    let graph = match input.get("graph") {
        None | Some(JsonValue::Null) => match stored_dataset {
            Some(ds) => GraphScope::Default(store.dataset_member_ids(ds)?),
            None => GraphScope::default(),
        },
        Some(JsonValue::String(iri)) => explicit(store, iri)?,
        Some(_) => {
            return Err(Error::InvalidValue(
                "graph must be one graph or dataset IRI string".into(),
            ));
        }
    };
    Ok(TemporalContext {
        graph,
        ..Default::default()
    })
}

fn explicit(store: &Store, iri: &str) -> Result<GraphScope> {
    oxrdf::NamedNode::new(iri)
        .map_err(|e| Error::InvalidValue(format!("invalid graph IRI '{iri}': {e}")))?;
    if store.is_dataset(iri)? {
        return Ok(GraphScope::Default(store.dataset_member_ids(iri)?));
    }
    // ROOT's well-known IRI resolves to ROOT; any other IRI to its registered
    // graph ids. An IRI that names no graph is refused rather than answered
    // with an empty scope, so "no rows" always means the graph has none.
    let ids = store.member_graph_ids(iri)?;
    if ids.is_empty() {
        return Err(Error::InvalidValue(format!(
            "unknown graph: {iri}; quipu_ask refuses rather than answering from another scope"
        )));
    }
    Ok(GraphScope::Default(ids))
}
