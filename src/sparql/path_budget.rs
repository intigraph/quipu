//! Bounded work for per-graph property path evaluation.
use super::TemporalContext;
use crate::error::{Error, Result};
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

thread_local! {
    // SQLite calls the progress hook synchronously on the evaluator thread.
    // Only a path leaf may spend this budget, not unrelated joins or filters.
    static ACTIVE: RefCell<Option<Arc<AtomicUsize>>> = const { RefCell::new(None) };
}

struct Restore(Option<Arc<AtomicUsize>>);

impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0.take());
    }
}

pub(super) fn with_scan_budget<T>(
    ctx: &TemporalContext,
    run: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _restore = Restore(ACTIVE.replace(ctx.path_steps.clone()));
    let result = run();
    if ctx
        .path_steps
        .as_ref()
        .is_some_and(|steps| steps.load(Ordering::Relaxed) > MAX_STEPS)
    {
        return Err(exhausted());
    }
    result
}

/// Charge one step per 16 VM instructions in full progress intervals.
/// A filtered scan or DISTINCT can visit many facts before returning a row.
pub(super) fn scan_exhausted() -> bool {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|steps| charge(steps, usize::from(super::progress::INTERVAL) / 16))
    })
}

fn charge(steps: &AtomicUsize, amount: usize) -> bool {
    steps.fetch_add(amount, Ordering::Relaxed) > MAX_STEPS - amount
}

fn exhausted() -> Error {
    Error::InvalidValue(format!(
        "property path per-graph step cap exceeded ({MAX_STEPS})"
    ))
}

pub(super) const MAX_GRAPHS: usize = 128;
pub(super) const MAX_STEPS: usize = 100_000;

pub(super) fn step(ctx: &TemporalContext) -> Result<()> {
    super::cancellation::check()?;
    if ctx.deadline.is_some_and(|deadline| deadline.passed()) {
        return Err(Error::QueryTimeout {
            elapsed_ms: 0,
            limit_ms: 0,
        });
    }
    if ctx
        .path_steps
        .as_ref()
        .is_some_and(|steps| charge(steps, 1))
    {
        return Err(exhausted());
    }
    Ok(())
}

pub(super) fn check_graphs(has_path: bool, count: usize) -> Result<()> {
    if has_path && count > MAX_GRAPHS {
        return Err(Error::InvalidValue(format!(
            "property path candidate graph cap exceeded ({MAX_GRAPHS}); restrict FROM NAMED or use a fixed GRAPH"
        )));
    }
    Ok(())
}

pub(super) fn contains_path(pattern: &GraphPattern) -> bool {
    match pattern {
        GraphPattern::Path { .. } => true,
        #[cfg(feature = "shacl")]
        GraphPattern::Lateral { left, right } => contains_path(left) || contains_path(right),
        GraphPattern::Join { left, right }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => contains_path(left) || contains_path(right),
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            contains_path(left)
                || contains_path(right)
                || expression.as_ref().is_some_and(expression_contains_path)
        }
        GraphPattern::Filter { inner, expr }
        | GraphPattern::Extend {
            inner,
            expression: expr,
            ..
        } => contains_path(inner) || expression_contains_path(expr),
        GraphPattern::OrderBy { inner, expression } => {
            contains_path(inner)
                || expression.iter().any(|order| match order {
                    OrderExpression::Asc(expr) | OrderExpression::Desc(expr) => {
                        expression_contains_path(expr)
                    }
                })
        }
        GraphPattern::Group {
            inner, aggregates, ..
        } => {
            contains_path(inner)
                || aggregates.iter().any(|(_, aggregate)| match aggregate {
                    AggregateExpression::CountSolutions { .. } => false,
                    AggregateExpression::FunctionCall { expr, .. } => {
                        expression_contains_path(expr)
                    }
                })
        }
        GraphPattern::Graph { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. }
        | GraphPattern::Service { inner, .. } => contains_path(inner),
        GraphPattern::Bgp { .. } | GraphPattern::Values { .. } => false,
    }
}

fn expression_contains_path(expr: &Expression) -> bool {
    use Expression::*;
    match expr {
        Exists(inner) => contains_path(inner),
        Or(a, b)
        | And(a, b)
        | Equal(a, b)
        | SameTerm(a, b)
        | Greater(a, b)
        | GreaterOrEqual(a, b)
        | Less(a, b)
        | LessOrEqual(a, b)
        | Add(a, b)
        | Subtract(a, b)
        | Multiply(a, b)
        | Divide(a, b) => expression_contains_path(a) || expression_contains_path(b),
        In(a, args) => expression_contains_path(a) || args.iter().any(expression_contains_path),
        UnaryPlus(inner) | UnaryMinus(inner) | Not(inner) => expression_contains_path(inner),
        If(a, b, c) => {
            expression_contains_path(a)
                || expression_contains_path(b)
                || expression_contains_path(c)
        }
        Coalesce(args) | FunctionCall(_, args) => args.iter().any(expression_contains_path),
        NamedNode(_) | Literal(_) | Variable(_) | Bound(_) => false,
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
        let store = Store::open_in_memory().unwrap();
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
            "SELECT * WHERE { GRAPH <urn:g0> { ?s <urn:p>+ ?o } }",
        )
        .unwrap();
    }

    #[test]
    fn graph_paths_nested_expressions_refuse_excess_graphs() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..=MAX_GRAPHS {
            store.overlay_create(&format!("urn:g{i}"), 0).unwrap();
        }
        for body in [
            "FILTER EXISTS { FILTER EXISTS { ?s <urn:p>+ ?o } }",
            "FILTER NOT EXISTS { ?s <urn:p>+ ?o }",
            "BIND(EXISTS { ?s <urn:p>+ ?o } AS ?found)",
            "OPTIONAL { ?s <urn:q> ?o FILTER EXISTS { ?s <urn:p>+ ?o } }",
            "MINUS { FILTER EXISTS { ?s <urn:p>+ ?o } }",
            "{ SELECT * WHERE { FILTER EXISTS { ?s <urn:p>+ ?o } } }",
            "{ FILTER EXISTS { ?s <urn:p>+ ?o } } UNION { ?s <urn:q> ?o }",
        ] {
            let query_text = format!("SELECT * WHERE {{ GRAPH ?g {{ {body} }} }}");
            let error = query(&store, &query_text).unwrap_err();
            assert!(
                error.to_string().contains("candidate graph cap"),
                "{body}: {error}"
            );
        }
    }

    #[test]
    fn graph_paths_exists_preserves_step_budget() {
        let store = Store::open_in_memory().unwrap();
        store.overlay_create("urn:g", 0).unwrap();
        for body in [
            "FILTER EXISTS { ?s <urn:p>+ ?o }",
            "FILTER NOT EXISTS { FILTER EXISTS { ?s <urn:p>+ ?o } }",
            "FILTER EXISTS { GRAPH ?nested { ?s <urn:p>+ ?o } }",
        ] {
            let ctx = TemporalContext {
                path_steps: Some(Default::default()),
                ..Default::default()
            };
            ctx.path_steps
                .as_ref()
                .unwrap()
                .store(MAX_STEPS, Ordering::Relaxed);
            let query_text = format!("SELECT * WHERE {{ GRAPH ?g {{ {body} }} }}");
            let error = super::super::query_temporal(&store, &query_text, &ctx).unwrap_err();
            assert!(error.to_string().contains("step cap"), "{body}: {error}");
        }
    }

    #[test]
    fn graph_paths_exists_allocates_and_exhausts_budget() {
        let mut store = Store::open_in_memory().unwrap();
        let graph = store.overlay_create("urn:g", 0).unwrap();
        let p = store.intern("urn:p").unwrap();
        let nodes: Vec<_> = (0..400)
            .map(|i| store.intern(&format!("urn:n{i}")).unwrap())
            .collect();
        for i in 0..nodes.len() {
            store
                .overlay_write(
                    graph,
                    Op::Assert,
                    nodes[i],
                    p,
                    Value::Ref(nodes[(i + 1) % nodes.len()]),
                    "2026-01-01T00:00:00Z",
                )
                .unwrap();
        }
        let error = query(
            &store,
            "SELECT * WHERE { GRAPH ?g { FILTER EXISTS { ?s <urn:p>+ ?o } } }",
        )
        .unwrap_err();
        assert!(error.to_string().contains("step cap"), "{error}");
    }

    const TYPE_PATH: &str = "SELECT ?g ?a ?b FROM NAMED <urn:small> FROM NAMED <urn:empty>
        WHERE { GRAPH ?g { ?a a+ ?b } } LIMIT 12";

    fn type_fixture() -> (Store, i64, i64) {
        let mut store = Store::open_in_memory().unwrap();
        let g = store.overlay_create("urn:small", 0).unwrap();
        store.overlay_create("urn:empty", 0).unwrap();
        let p = store
            .intern("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")
            .unwrap();
        let class = store.intern("urn:class").unwrap();
        for name in ["urn:a", "urn:b"] {
            let s = store.intern(name).unwrap();
            store
                .overlay_write(
                    g,
                    Op::Assert,
                    s,
                    p,
                    Value::Ref(class),
                    "2026-01-01T00:00:00Z",
                )
                .unwrap();
        }
        (store, g, p)
    }

    fn assert_type_union(store: &Store) {
        let mut expected = Vec::new();
        for graph in ["urn:small", "urn:empty"] {
            let id = store.lookup(graph).unwrap().unwrap();
            let fixed = format!("SELECT ?a ?b WHERE {{ GRAPH <{graph}> {{ ?a a+ ?b }} }}");
            let result = query(store, &fixed).unwrap();
            assert_eq!(
                result.rows().len(),
                if graph == "urn:small" { 2 } else { 0 }
            );
            for row in result.rows() {
                let (Value::Ref(a), Value::Ref(b)) = (&row["a"], &row["b"]) else {
                    panic!("expected node endpoints");
                };
                expected.push((id, *a, *b));
            }
        }
        let result = query(store, TYPE_PATH).unwrap();
        let mut actual = Vec::new();
        for row in result.rows() {
            let (Value::Ref(g), Value::Ref(a), Value::Ref(b)) = (&row["g"], &row["a"], &row["b"])
            else {
                panic!("expected named graph and node endpoints");
            };
            actual.push((*g, *a, *b));
        }
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }

    #[test]
    fn graph_paths_type_seed_ignores_unrelated_graphs() {
        let (store, _, p) = type_fixture();
        let class = store.intern("urn:other-class").unwrap();
        store
            .conn
            .execute_batch(
                "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<60000)
             INSERT INTO terms(iri) SELECT 'urn:unrelated:' || i FROM ids;",
            )
            .unwrap();
        for name in ["urn:noise1", "urn:noise2"] {
            let other = store.overlay_create(name, 0).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO transactions(timestamp) VALUES('2026-01-02')",
                    [],
                )
                .unwrap();
            let inserted = store
                .conn
                .execute(
                    "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
                 SELECT id,?1,?2,?3,(SELECT MAX(id) FROM transactions),'2026-01-02',1
                 FROM terms WHERE iri LIKE 'urn:unrelated:%'",
                    rusqlite::params![p, Value::Ref(class).to_bytes(), other],
                )
                .unwrap();
            assert_eq!(inserted, 60_000);
        }
        assert!(store.search_config().query_timeout_ms > 0);
        assert_type_union(&store);
    }

    #[test]
    fn graph_paths_charge_sql_before_distinct_rows_escape() {
        let (mut store, g, p) = type_fixture();
        // Many physical assertions collapse to two logical edges. Charging
        // only rows returned by DISTINCT misses the entire scan.
        let duplicate = |store: &Store, start: i64, end: i64| {
            store.conn.execute(
                "WITH RECURSIVE copies(i) AS (VALUES(?1) UNION ALL SELECT i+1 FROM copies WHERE i<?2)
                 INSERT INTO transactions(id,timestamp) SELECT i,'2026-01-02' FROM copies",
                [start, end],
            ).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
                 SELECT e,a,v,g,id,valid_from,op FROM facts CROSS JOIN transactions
                 WHERE g=?1 AND a=?2 AND tx<10000 AND id BETWEEN ?3 AND ?4",
                    [g, p, start, end],
                )
                .unwrap();
        };
        duplicate(&store, 10000, 12047);
        let text = TYPE_PATH;
        let ctx = TemporalContext {
            path_steps: Some(Default::default()),
            deadline: Some(crate::time::Deadline::after_millis(5000)),
            ..Default::default()
        };
        ctx.path_steps
            .as_ref()
            .unwrap()
            .store(MAX_STEPS - 128, Ordering::Relaxed);
        let err = super::super::query_temporal(&store, text, &ctx).unwrap_err();
        assert!(err.to_string().contains("step cap"), "{err}");
        assert_type_union(&store);

        // A fresh graph budget also bounds the scan with the timer disabled.
        store.search_config_mut().query_timeout_ms = 0;
        duplicate(&store, 12048, 45000);
        let err = query(&store, text).unwrap_err();
        assert!(err.to_string().contains("step cap"), "{err}");
        let fixed = "SELECT ?a ?b WHERE { GRAPH <urn:small> { ?a a+ ?b } }";
        assert_eq!(query(&store, fixed).unwrap().rows().len(), 2);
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
