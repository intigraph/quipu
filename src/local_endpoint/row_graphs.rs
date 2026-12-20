//! Exact per-row graph provenance for a SELECT over several graphs.
//!
//! The answer itself is evaluated unchanged. A companion query is then run on
//! the same snapshot: every triple pattern that reads the merged default
//! graph becomes `GRAPH ?v { tp }` with `?v` ranging over exactly the default
//! graphs, and every explicit `GRAPH` pattern copies its graph into a fresh
//! variable. The outer `LIMIT`, `OFFSET`, `DISTINCT` and `REDUCED` are
//! dropped so that every derivation is seen. A row's provenance is the union
//! of the graphs of every derivation whose projected bindings equal that row.
//!
//! Anything this rewrite cannot prove (property paths, aggregates, nested
//! limits, `EXISTS`, nested `GRAPH`, a truncated companion, a row with no
//! matching derivation, a graph outside the admitted selection) returns
//! `None`, and the caller keeps the conservative `dataset` superset.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use spargebra::Query;
use spargebra::algebra::{Expression, GraphPattern, QueryDataset};
use spargebra::term::{NamedNode, NamedNodePattern, Variable};

use crate::Store;

/// Prefix of the companion query's provenance variables.
const PREFIX: &str = "quipu_row_graph_";

/// The exact graphs of every row of `body`, parallel to `body["rows"]`.
pub(crate) fn exact(
    store: &Store,
    input: &Value,
    body: &Value,
    selected: &BTreeSet<String>,
) -> Option<Vec<Vec<String>>> {
    let rows = body.get("rows")?.as_array()?;
    let text = input.get("query")?.as_str()?;
    if text.contains(PREFIX) {
        return None;
    }
    let parsed = crate::sparql_structure::parse_query(crate::sparql::sparql_parser(), text)
        .ok()?
        .ok()?;
    let Query::Select {
        dataset,
        pattern,
        base_iri,
    } = parsed
    else {
        return None;
    };
    let field = input.get("graph").map(Value::as_str);
    let from = dataset
        .as_ref()
        .map_or_else(Vec::new, |d| d.default.clone());
    // No FROM and no `graph` field: the default graph is ROOT, which only a
    // query reading nothing outside its explicit GRAPH patterns can leave be.
    let defaults = match (from.is_empty(), field) {
        (false, None) => from,
        (true, Some(Some(graph))) => vec![NamedNode::new(graph).ok()?],
        (true, None) => Vec::new(),
        _ => return None,
    };
    let original: Vec<NamedNode> = dataset.and_then(|d| d.named).unwrap_or_default();
    let mut named: Vec<NamedNode> = defaults.clone();
    for n in &original {
        if !named.contains(n) {
            named.push(n.clone());
        }
    }
    let GraphPattern::Project { inner, variables } = outer(&pattern) else {
        return None;
    };
    let mut rewrite = Rewrite {
        defaults: &defaults,
        restrict: original.iter().any(|g| !defaults.contains(g)),
        widened: defaults.iter().any(|g| !original.contains(g)),
        original: &original,
        vars: Vec::new(),
    };
    let inner = rewrite.pattern(inner)?;
    let provenance = rewrite.vars;
    let mut projected = variables.clone();
    projected.extend(provenance.iter().cloned());
    let companion = Query::Select {
        dataset: Some(QueryDataset {
            default: defaults.clone(),
            named: Some(named),
        }),
        pattern: GraphPattern::Project {
            inner: Box::new(inner),
            variables: projected,
        },
        base_iri,
    };
    let mut request = json!({"query": companion.to_string()});
    if let Some(verbose) = input.get("verbose") {
        request["verbose"] = verbose.clone();
    }
    let derived = crate::tool_query(store, &request).ok()?;
    if derived.get("truncated").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let names: Vec<&str> = variables.iter().map(Variable::as_str).collect();
    let graph_of = rendered_graphs(store, selected)?;
    let mut by_row: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in derived.get("rows")?.as_array()? {
        let graphs = by_row.entry(key(row, &names)).or_default();
        for v in &provenance {
            if let Some(value) = row.get(v.as_str()) {
                graphs.insert(graph_of.get(value.as_str()?)?.clone());
            }
        }
    }
    rows.iter()
        .map(|row| {
            let graphs = by_row.get(&key(row, &names))?;
            (!graphs.is_empty()).then(|| graphs.iter().cloned().collect())
        })
        .collect()
}

/// The pattern under the outer solution modifiers that limit or deduplicate.
fn outer(mut pattern: &GraphPattern) -> &GraphPattern {
    loop {
        match pattern {
            GraphPattern::Slice { inner, .. }
            | GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner } => pattern = inner,
            _ => return pattern,
        }
    }
}

/// A row's identity over the original projection, unbound variables included.
fn key(row: &Value, names: &[&str]) -> String {
    let projected: Vec<&Value> = names
        .iter()
        .map(|n| row.get(*n).unwrap_or(&Value::Null))
        .collect();
    serde_json::to_string(&projected).unwrap_or_default()
}

/// Each admitted graph by its rendered form, full or prefix-compacted.
fn rendered_graphs(store: &Store, selected: &BTreeSet<String>) -> Option<BTreeMap<String, String>> {
    let prefixes = crate::compact::PrefixMap::from_store(store).ok()?;
    let mut map = BTreeMap::new();
    for graph in selected {
        for name in [graph.clone(), prefixes.compact(graph)] {
            // A compact name can itself be a different admitted absolute IRI.
            if map
                .insert(name, graph.clone())
                .is_some_and(|old| old != *graph)
            {
                return None;
            }
        }
    }
    Some(map)
}

struct Rewrite<'a> {
    defaults: &'a [NamedNode],
    /// Whether `GRAPH ?v` must be restricted to the default graphs, because
    /// the companion's named graphs also include `FROM NAMED` graphs.
    restrict: bool,
    /// Whether the companion's named graphs exceed the query's `FROM NAMED`,
    /// so a query's own `GRAPH ?g` must be held to its original range.
    widened: bool,
    original: &'a [NamedNode],
    vars: Vec<Variable>,
}

fn within(v: &Variable, graphs: &[NamedNode]) -> Expression {
    let graphs = graphs.iter().cloned().map(Expression::NamedNode).collect();
    Expression::In(Box::new(Expression::Variable(v.clone())), graphs)
}

// The companion evaluates expressions again, even in branches whose result
// is absent from the projection. Use the engine's recursive stability check.
fn stable(expr: &Expression) -> bool {
    crate::sparql::filter_drive::stable_vars(expr, &mut Default::default())
}

// GRAPH interiors and the right of MINUS are copied without rewriting.
// Inspect them too, refusing any opaque plan or nested graph scope.
fn repeatable(p: &GraphPattern, allow_graph: bool) -> bool {
    use GraphPattern as G;
    let check = |p: &GraphPattern| repeatable(p, allow_graph);
    match p {
        G::Bgp { .. } | G::Values { .. } => true,
        G::Graph { inner, .. } if allow_graph => repeatable(inner, false),
        G::Join { left, right } | G::Union { left, right } | G::Minus { left, right } => {
            check(left) && check(right)
        }
        G::LeftJoin {
            left,
            right,
            expression,
        } => expression.as_ref().is_none_or(stable) && check(left) && check(right),
        G::Filter { inner, expr }
        | G::Extend {
            inner,
            expression: expr,
            ..
        } => stable(expr) && check(inner),
        G::Project { inner, .. } | G::Distinct { inner } | G::Reduced { inner } => check(inner),
        G::OrderBy { inner, expression } => stable_order(expression) && check(inner),
        _ => false,
    }
}

fn stable_order(order: &[spargebra::algebra::OrderExpression]) -> bool {
    use spargebra::algebra::OrderExpression::{Asc, Desc};
    order.iter().all(|e| match e {
        Asc(expr) | Desc(expr) => stable(expr),
    })
}

impl Rewrite<'_> {
    fn fresh(&mut self) -> Variable {
        let v = Variable::new_unchecked(format!("{PREFIX}{}", self.vars.len()));
        self.vars.push(v.clone());
        v
    }

    fn sub(&mut self, p: &GraphPattern) -> Option<Box<GraphPattern>> {
        self.pattern(p).map(Box::new)
    }

    fn pattern(&mut self, p: &GraphPattern) -> Option<GraphPattern> {
        use GraphPattern as G;
        Some(match p {
            G::Bgp { patterns } => {
                if self.defaults.is_empty() && !patterns.is_empty() {
                    return None;
                }
                let mut out = G::Bgp {
                    patterns: Vec::new(),
                };
                for tp in patterns {
                    let v = self.fresh();
                    let mut one = G::Graph {
                        name: NamedNodePattern::Variable(v.clone()),
                        inner: Box::new(G::Bgp {
                            patterns: vec![tp.clone()],
                        }),
                    };
                    if self.restrict {
                        one = G::Filter {
                            expr: within(&v, self.defaults),
                            inner: Box::new(one),
                        };
                    }
                    out = G::Join {
                        left: Box::new(out),
                        right: Box::new(one),
                    };
                }
                out
            }
            G::Graph { name, inner } => {
                if !repeatable(inner, false) {
                    return None;
                }
                let mut graph = p.clone();
                let expression = match name {
                    NamedNodePattern::NamedNode(n) => Expression::NamedNode(n.clone()),
                    NamedNodePattern::Variable(v) => {
                        if self.widened {
                            graph = G::Filter {
                                expr: within(v, self.original),
                                inner: Box::new(graph),
                            };
                        }
                        Expression::Variable(v.clone())
                    }
                };
                G::Extend {
                    inner: Box::new(graph),
                    variable: self.fresh(),
                    expression,
                }
            }
            G::Join { left, right } => G::Join {
                left: self.sub(left)?,
                right: self.sub(right)?,
            },
            G::Union { left, right } => G::Union {
                left: self.sub(left)?,
                right: self.sub(right)?,
            },
            G::LeftJoin {
                left,
                right,
                expression,
            } => {
                if expression.as_ref().is_some_and(|e| !stable(e)) {
                    return None;
                }
                G::LeftJoin {
                    left: self.sub(left)?,
                    right: self.sub(right)?,
                    expression: expression.clone(),
                }
            }
            G::Filter { expr, inner } if stable(expr) => G::Filter {
                expr: expr.clone(),
                inner: self.sub(inner)?,
            },
            G::Extend {
                inner,
                variable,
                expression,
            } if stable(expression) => G::Extend {
                inner: self.sub(inner)?,
                variable: variable.clone(),
                expression: expression.clone(),
            },
            // A widened named dataset could let the unchanged right side
            // remove only some derivations of the same projected row.
            G::Minus { left, right } if !self.widened && repeatable(right, true) => G::Minus {
                left: self.sub(left)?,
                right: right.clone(),
            },
            G::Values { .. } => p.clone(),
            G::OrderBy { inner, expression } if stable_order(expression) => G::OrderBy {
                inner: self.sub(inner)?,
                expression: expression.clone(),
            },
            G::Distinct { inner } => G::Distinct {
                inner: self.sub(inner)?,
            },
            G::Reduced { inner } => G::Reduced {
                inner: self.sub(inner)?,
            },
            G::Project { inner, variables } => {
                let before = self.vars.len();
                let inner = self.sub(inner)?;
                let mut variables = variables.clone();
                variables.extend(self.vars[before..].iter().cloned());
                G::Project { inner, variables }
            }
            // Paths may cross graphs; aggregates, nested limits, laterals and
            // services have no per-derivation attribution here.
            _ => return None,
        })
    }
}

#[test]
fn rewrite_checks_nested_expressions_even_in_copied_patterns() {
    let graphs = [NamedNode::new("urn:example:g").unwrap()];
    for (clause, accepted) in [
        ("FILTER(IF(true, RAND() < 0.5, false))", false),
        ("BIND(CONCAT(STRUUID(), 'x') AS ?hidden)", false),
        ("OPTIONAL { ?s ?p ?t FILTER(!(RAND() > 0.5)) }", false),
        ("GRAPH ?g { ?s ?p ?t FILTER(STR(NOW()) != '') }", false),
        ("MINUS { ?s ?p ?t BIND(STR(UUID()) AS ?v) }", false),
        ("FILTER(STRLEN(STR(?n)) > 0)", true),
        ("BIND(CONCAT(STR(?n), 'RAND()') AS ?hidden)", true),
        ("OPTIONAL { ?s ?p ?t FILTER(BOUND(?t)) }", true),
    ] {
        let text = format!("SELECT ?s WHERE {{ ?s ?p ?n . {clause} }}");
        let Query::Select { pattern, .. } =
            crate::sparql::sparql_parser().parse_query(&text).unwrap()
        else {
            unreachable!()
        };
        let mut rewrite = Rewrite {
            defaults: &graphs,
            original: &graphs,
            restrict: false,
            widened: false,
            vars: Vec::new(),
        };
        assert_eq!(rewrite.pattern(&pattern).is_some(), accepted, "{clause}");
    }
}
