//! The graphs a `GRAPH ?g` pattern ranges, one entry per graph IRI.
//!
//! One graph can be registered under two ids. A split store keeps the fenced
//! name in the legacy file and the owner file has its own; an attached layer
//! names its graphs in its own term space, and the main file or another layer
//! may name the same IRI. An answer must carry one id for the IRI, the one
//! `VALUES` and every other pattern bind, or an equal name joins nothing and
//! the query answers no rows without an error.
use super::{Result, Store, TemporalContext};
use std::sync::Arc;

// Bind joins evaluate GRAPH once per row. Keep the registry walk and alias
// resolution local to one store and read snapshot, before any seed filtering.
pub(crate) struct Snapshot {
    dataset: Option<Vec<i64>>,
    candidates: Option<Arc<Vec<i64>>>,
    graphs: Option<Arc<Vec<NamedGraph>>>,
}

pub(in crate::sparql) struct Guard<'a> {
    store: &'a Store,
    outer: Option<Snapshot>,
}

impl<'a> Guard<'a> {
    pub(in crate::sparql) fn install(store: &'a Store, ctx: &TemporalContext) -> Self {
        let outer = store.query_graphs.replace(Some(Snapshot {
            dataset: ctx.named_dataset.clone(),
            candidates: ctx.graph_candidates.clone(),
            graphs: None,
        }));
        Self { store, outer }
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.store.query_graphs.replace(self.outer.take());
    }
}

#[derive(Clone)]
pub(in crate::sparql) struct NamedGraph {
    pub(in crate::sparql) iri: String,
    /// The id bindings carry for this graph's name.
    pub(in crate::sparql) name: i64,
    /// Every id the graph's facts may be stored under.
    pub(in crate::sparql) ids: Vec<i64>,
}

pub(in crate::sparql) fn shared_candidates(
    store: &Store,
    ctx: &TemporalContext,
) -> Result<Arc<Vec<NamedGraph>>> {
    // A local FILTER can narrow a single GRAPH. Never read or populate the
    // query-wide entry for a different scope. Seed restrictions are applied by the caller.
    let matches = |snapshot: &Snapshot| {
        snapshot.dataset == ctx.named_dataset && snapshot.candidates == ctx.graph_candidates
    };
    if let Some(snapshot) = store.query_graphs.borrow().as_ref().filter(|s| matches(s))
        && let Some(graphs) = &snapshot.graphs
    {
        return Ok(graphs.clone());
    }
    let graphs = Arc::new(candidates(store, ctx)?);
    if let Some(snapshot) = store
        .query_graphs
        .borrow_mut()
        .as_mut()
        .filter(|s| matches(s))
    {
        snapshot.graphs = Some(graphs.clone());
    }
    Ok(graphs)
}

/// The visible named graphs, in registry order. Without attached files each
/// registered graph is its own entry and no dictionary lookup is made. With
/// them, only the graphs an attached file contributes need one.
pub(in crate::sparql) fn candidates(
    store: &Store,
    ctx: &TemporalContext,
) -> Result<Vec<NamedGraph>> {
    let outside = |set: Option<&Vec<i64>>, g: i64| set.is_some_and(|visible| !visible.contains(&g));
    let mut graphs: Vec<NamedGraph> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    let attached = store.attached_graphs();
    for graph in store.list_graphs(None, None)? {
        if graph.g == 0
            || (ctx.named_dataset.is_none()
                && crate::store::inferred::is_inferred_graph_iri(&graph.iri))
            || outside(ctx.named_dataset.as_ref(), graph.g)
            || outside(ctx.graph_candidates.as_deref(), graph.g)
        {
            continue;
        }
        let mut name = graph.g;
        if store.alias_view {
            // The same choice of id as a constant IRI in VALUES.
            name = store
                .lookup_all(&graph.iri)?
                .first()
                .copied()
                .unwrap_or(name);
        } else if attached.binary_search(&graph.g).is_ok() {
            // That choice again, through cached statements: this runs once per
            // evaluation of the pattern. The main file's ids are canonical.
            name = store.canonical_id(graph.g)?;
        }
        if store.alias_view || !attached.is_empty() {
            if let Some(&at) = seen.get(&name) {
                let known: &mut NamedGraph = &mut graphs[at];
                known.ids.push(graph.g);
                continue;
            }
            seen.insert(name, graphs.len());
        }
        graphs.push(NamedGraph {
            iri: graph.iri,
            name,
            ids: vec![graph.g],
        });
    }
    Ok(graphs)
}
