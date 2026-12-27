//! Which store a central `/query` must read (aegis-n0wc.5 milestone 2).
//!
//! docs/design/per-graph-writable-stores.md, "Terms, links and query
//! semantics": explicit `GRAPH`/`FROM` route to exact owners; default ROOT is
//! unchanged; a known selected graph never answers as an empty success when
//! it cannot be read; no partial default answers. This module only PLANS: it
//! classifies the query's dataset against the pinned graph-set catalog and
//! grants nothing. Authority is decided separately (central reader authority
//! carried, never widened: sattler ruling B on aegis-n0wc.5).
//!
//! - A query that names no routed graph is [`DatasetPlan::Legacy`] and is
//!   evaluated exactly as before.
//! - A query that names a routed graph in `FROM`, `FROM NAMED` or
//!   `GRAPH <iri>` is [`DatasetPlan::Composed`] over EXACTLY the graphs it
//!   reads: ROOT when the default graph is implicit, the `FROM` graphs when
//!   it is explicit, plus every named graph. Each must be a catalog member.
//! - `GRAPH ?g` whose variable is bound by `VALUES` in the same group reads
//!   exactly the graphs listed there, as if each were named by `GRAPH <iri>`.
//! - Any other `GRAPH ?g` without `FROM NAMED` ranges every named graph. With
//!   routed graphs configured, the legacy store would silently omit them, and
//!   the catalog does not enumerate every legacy graph to compose them, so it
//!   refuses and asks for `FROM NAMED` or `VALUES`.
//! - `SERVICE` never joins a composed read.
// Dormant like `open_attached_cut`: no production caller until the central
// composed route is wired (aegis-n0wc.5 milestone 2).
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeSet;

use spargebra::Query;
use spargebra::term::NamedNodePattern;

use super::root_scope::{Scope, visit_scopes};
use crate::error::Error;
use crate::graph_catalog::GraphSetCatalog;

/// The store a query reads.
#[derive(Debug, PartialEq, Eq)]
pub enum DatasetPlan {
    /// No routed graph is read: the unchanged legacy evaluation.
    Legacy,
    /// A composed read over exactly these logical graphs (canonical order).
    Composed { graphs: BTreeSet<String> },
}

/// Why a query cannot be planned. Each names what the caller can change.
#[derive(Debug, PartialEq, Eq)]
pub enum PlanRefusal {
    /// `GRAPH ?g` over an implicit named-graph set, with no `VALUES` bounding
    /// it, while routed graphs exist.
    VariableGraphNeedsFromNamed,
    /// A composed query reads a graph the catalog does not admit.
    UncomposableGraph(String),
    /// A composed query uses `SERVICE`.
    ServiceInComposedRead,
    /// More logical graphs than one composed read may select.
    TooManyGraphs { selected: usize, limit: usize },
    /// More physical owner files (routed owners plus legacy) than one
    /// composed read may attach.
    TooManyOwners { selected: usize, limit: usize },
}

impl std::fmt::Display for PlanRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VariableGraphNeedsFromNamed => f.write_str(
                "GRAPH ?g would omit graphs stored in routed owner files; \
                 name the graphs it may range with FROM NAMED, or bind the \
                 variable with VALUES in the same group",
            ),
            Self::UncomposableGraph(g) => write!(
                f,
                "{g} is not admitted to composed reads; a query reading a routed \
                 graph may only read graph-set members"
            ),
            Self::ServiceInComposedRead => {
                f.write_str("SERVICE cannot join a read of routed graphs")
            }
            Self::TooManyGraphs { selected, limit } => {
                write!(
                    f,
                    "composed read selects {selected} graphs; the limit is {limit}"
                )
            }
            Self::TooManyOwners { selected, limit } => {
                write!(
                    f,
                    "composed read attaches {selected} owner files; the limit is {limit}"
                )
            }
        }
    }
}

impl From<PlanRefusal> for Error {
    fn from(refusal: PlanRefusal) -> Self {
        Error::InvalidValue(refusal.to_string())
    }
}

/// Plan an already parsed query against the pinned catalog. `limit` bounds
/// the physical owner files (routed owners plus legacy) one read may attach;
/// the catalog's own `max_graphs` bounds the logical members.
pub fn plan(
    query: &Query,
    catalog: &GraphSetCatalog,
    limit: usize,
) -> std::result::Result<DatasetPlan, PlanRefusal> {
    plan_inner(query, catalog, limit, false)
}

/// Resolve every scope for an owner-qualified historical query, including an
/// entirely legacy selection. The caller must enforce a single owner.
pub fn plan_owner_history(
    query: &Query,
    catalog: &GraphSetCatalog,
    limit: usize,
) -> std::result::Result<DatasetPlan, PlanRefusal> {
    plan_inner(query, catalog, limit, true)
}

/// The graphs a query text reads, before any catalog is consulted.
pub(crate) struct Selection {
    /// Every graph the text names, plus ROOT for an implicit default graph.
    pub(crate) graphs: BTreeSet<String>,
    /// A `GRAPH ?g` ranges every named graph; `graphs` cannot list them.
    pub(crate) unbounded: bool,
    service: bool,
}

pub(crate) fn selection(query: &Query) -> Selection {
    let dataset = match query {
        Query::Select { dataset, .. }
        | Query::Ask { dataset, .. }
        | Query::Construct { dataset, .. }
        | Query::Describe { dataset, .. } => dataset.as_ref(),
    };
    let mut named = BTreeSet::new();
    let mut variable_graph = false;
    let mut unbounded = false;
    let mut service = false;
    let _ = visit_scopes(query, |scope| {
        match scope {
            Scope::Graph(NamedNodePattern::NamedNode(iri)) => {
                named.insert(iri.as_str().to_owned());
            }
            Scope::Graph(NamedNodePattern::Variable(_)) => variable_graph = true,
            Scope::Service => service = true,
        }
        Ok::<(), Error>(())
    });
    let from_named = dataset.and_then(|d| d.named.as_ref());
    let explicit_default = dataset.map(|d| &d.default).filter(|d| !d.is_empty());
    let mut graphs = BTreeSet::new();
    match explicit_default {
        Some(default) => graphs.extend(default.iter().map(|g| g.as_str().to_owned())),
        None => {
            graphs.insert(crate::schema::ROOT_GRAPH_IRI.to_owned());
        }
    }
    if let Some(from_named) = from_named {
        graphs.extend(from_named.iter().map(|g| g.as_str().to_owned()));
    }
    graphs.extend(named);
    if variable_graph && from_named.is_none() {
        let range = super::graph_range::graph_range(query);
        unbounded = range.unbounded;
        // ROOT is the default graph; a graph variable never binds it.
        graphs.extend(
            range
                .graphs
                .into_iter()
                .filter(|g| g != crate::schema::ROOT_GRAPH_IRI),
        );
    }
    Selection {
        graphs,
        unbounded,
        service,
    }
}

fn plan_inner(
    query: &Query,
    catalog: &GraphSetCatalog,
    limit: usize,
    history: bool,
) -> std::result::Result<DatasetPlan, PlanRefusal> {
    if !history && !catalog.has_routed_members() {
        return Ok(DatasetPlan::Legacy);
    }
    let Selection {
        graphs,
        unbounded,
        service,
    } = selection(query);
    if unbounded {
        return Err(PlanRefusal::VariableGraphNeedsFromNamed);
    }
    let routed = graphs
        .iter()
        .any(|g| catalog.member_is_routed(g) == Some(true));
    if !history && !routed {
        return Ok(DatasetPlan::Legacy);
    }
    if service {
        return Err(PlanRefusal::ServiceInComposedRead);
    }
    if let Some(g) = graphs
        .iter()
        .find(|g| catalog.member_is_routed(g).is_none())
    {
        return Err(PlanRefusal::UncomposableGraph(g.clone()));
    }
    if graphs.len() > catalog.max_graphs() {
        return Err(PlanRefusal::TooManyGraphs {
            selected: graphs.len(),
            limit: catalog.max_graphs(),
        });
    }
    // Physical reservations count owner files, not logical members: graphs
    // sharing one file need one attach (per-graph-writable-stores.md).
    let owners = graphs
        .iter()
        .filter_map(|g| catalog.owner_key(g))
        .collect::<BTreeSet<_>>()
        .len();
    if owners > limit {
        return Err(PlanRefusal::TooManyOwners {
            selected: owners,
            limit,
        });
    }
    Ok(DatasetPlan::Composed { graphs })
}

#[cfg(test)]
#[path = "dataset_plan_tests.rs"]
mod tests;
