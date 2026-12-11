//! Bounded work for per-graph property path evaluation.
use super::TemporalContext;
use crate::error::{Error, Result};
use spargebra::algebra::GraphPattern;
use std::sync::atomic::Ordering;

pub(super) const MAX_GRAPHS: usize = 128;
pub(super) const MAX_STEPS: usize = 100_000;

pub(super) fn step(ctx: &TemporalContext) -> Result<()> {
    if ctx.deadline.is_some_and(|deadline| deadline.passed()) {
        return Err(Error::QueryTimeout {
            elapsed_ms: 0,
            limit_ms: 0,
        });
    }
    if ctx
        .path_steps
        .as_ref()
        .is_some_and(|steps| steps.fetch_add(1, Ordering::Relaxed) >= MAX_STEPS)
    {
        return Err(Error::InvalidValue(format!(
            "property path per-graph step cap exceeded ({MAX_STEPS})"
        )));
    }
    Ok(())
}

pub(super) fn check_graphs(has_path: bool, count: usize) -> Result<()> {
    if has_path && count > MAX_GRAPHS {
        return Err(Error::InvalidValue(format!(
            "property path candidate graph cap exceeded ({MAX_GRAPHS}); restrict FROM NAMED or bind the graph"
        )));
    }
    Ok(())
}

pub(super) fn contains_path(pattern: &GraphPattern) -> bool {
    match pattern {
        GraphPattern::Path { .. } => true,
        GraphPattern::Join { left, right }
        | GraphPattern::LeftJoin { left, right, .. }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => contains_path(left) || contains_path(right),
        GraphPattern::Filter { inner, .. }
        | GraphPattern::Graph { inner, .. }
        | GraphPattern::Extend { inner, .. }
        | GraphPattern::OrderBy { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. }
        | GraphPattern::Group { inner, .. }
        | GraphPattern::Service { inner, .. } => contains_path(inner),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Op, sparql::query, store::Store, types::Value};

    #[test]
    fn graph_paths_cycles_and_isolation() {
        let mut store = Store::open_in_memory().unwrap();
        let p = store.intern("urn:p").unwrap();
        let a = store.intern("urn:a").unwrap();
        let b = store.intern("urn:b").unwrap();
        let c = store.intern("urn:c").unwrap();
        let g1 = store.overlay_create("urn:g1", 0).unwrap();
        let g2 = store.overlay_create("urn:g2", 0).unwrap();
        for (g, s, o) in [(g1, a, b), (g1, b, a), (g2, b, c)] {
            store
                .overlay_write(g, Op::Assert, s, p, Value::Ref(o), "2026-01-01T00:00:00Z")
                .unwrap();
        }
        let result = query(
            &store,
            "SELECT ?g ?a ?b WHERE { GRAPH ?g { ?a <urn:p>+ ?b } }",
        )
        .unwrap();
        let mut actual: Vec<_> = result
            .rows()
            .iter()
            .map(|row| {
                let id = |name: &str| match row[name] {
                    Value::Ref(id) => id,
                    ref other => panic!("expected graph term, got {other:?}"),
                };
                (id("g"), id("a"), id("b"))
            })
            .collect();
        let mut expected = vec![(g1, a, a), (g1, a, b), (g1, b, a), (g1, b, b), (g2, b, c)];
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }

    #[test]
    fn graph_paths_graph_cap_and_dataset_restriction() {
        let mut store = Store::open_in_memory().unwrap();
        for i in 0..=MAX_GRAPHS {
            store.overlay_create(&format!("urn:g{i}"), 0).unwrap();
        }
        let error = query(&store, "SELECT * WHERE { GRAPH ?g { ?s <urn:p>+ ?o } }").unwrap_err();
        assert!(error.to_string().contains("candidate graph cap"), "{error}");
        query(
            &store,
            "SELECT * FROM NAMED <urn:g0> WHERE { GRAPH ?g { ?s <urn:p>+ ?o } }",
        )
        .unwrap();
        query(
            &store,
            "SELECT * WHERE { VALUES ?g { <urn:g0> } GRAPH ?g { ?s <urn:p>+ ?o } }",
        )
        .unwrap();
    }

    #[test]
    fn graph_paths_step_cap_and_deadline() {
        let ctx = TemporalContext {
            path_steps: Some(Default::default()),
            ..Default::default()
        };
        ctx.path_steps
            .as_ref()
            .unwrap()
            .store(MAX_STEPS, Ordering::Relaxed);
        let store = Store::open_in_memory().unwrap();
        let error = super::super::query_temporal(&store, "SELECT * WHERE { ?s <urn:p>+ ?o }", &ctx)
            .unwrap_err();
        assert!(error.to_string().contains("step cap"), "{error}");
        let expired = TemporalContext {
            deadline: Some(crate::time::Deadline::after_millis(0)),
            ..Default::default()
        };
        assert!(matches!(step(&expired), Err(Error::QueryTimeout { .. })));
    }
}
