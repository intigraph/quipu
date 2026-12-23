//! The graphs a `GRAPH ?g` pattern ranges, one entry per graph IRI.
//!
//! A split store registers one graph under two ids: the legacy file keeps the
//! fenced name and the owner file has its own. An answer must carry one id for
//! the IRI, the one `VALUES` and every other pattern bind, or an equal name
//! joins nothing and the query answers no rows without an error.
use super::{Result, Store, TemporalContext};

pub(in crate::sparql) struct NamedGraph {
    pub(in crate::sparql) iri: String,
    /// The id bindings carry for this graph's name.
    pub(in crate::sparql) name: i64,
    /// Every id the graph's facts may be stored under.
    pub(in crate::sparql) ids: Vec<i64>,
}

/// The visible named graphs, in registry order. Without a composed view each
/// registered graph is its own entry and no dictionary lookup is made.
pub(in crate::sparql) fn candidates(
    store: &Store,
    ctx: &TemporalContext,
) -> Result<Vec<NamedGraph>> {
    let outside = |set: Option<&Vec<i64>>, g: i64| set.is_some_and(|visible| !visible.contains(&g));
    let mut graphs: Vec<NamedGraph> = Vec::new();
    let mut seen = std::collections::HashMap::new();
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
