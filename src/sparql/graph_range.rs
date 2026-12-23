//! Which graphs a query's `GRAPH ?g` patterns can range, read from the text.
//!
//! `VALUES ?g { <a> <b> } GRAPH ?g { … }` can only answer from `<a>` and
//! `<b>`: a solution naming any other graph is lost in the join. A planner may
//! then read exactly those graphs. That holds only where dropping the other
//! graphs' solutions early cannot change the answer, so a range passes inward
//! through joins, unions and left operands, and never into:
//! - the right side of `OPTIONAL`, where a match in another graph decides
//!   whether the left row stays unextended (its left side's range does pass);
//! - a subselect that does not project the variable, or that has a `LIMIT`.
//!
//! Anything not proven is reported as unbounded; the caller refuses it.
use std::collections::BTreeSet;

use spargebra::Query;
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern as GP, OrderExpression};
use spargebra::term::{GroundTerm, NamedNodePattern, Variable};

type Names = BTreeSet<String>;

/// Every graph the bounded variables name, and whether any is unbounded.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GraphRange {
    pub(crate) graphs: Names,
    pub(crate) unbounded: bool,
}

/// Work bound: deep join chains re-read their siblings. Past it, unbounded.
const MAX_STEPS: usize = 100_000;

pub(crate) fn graph_range(query: &Query) -> GraphRange {
    let (Query::Select { pattern, .. }
    | Query::Ask { pattern, .. }
    | Query::Construct { pattern, .. }
    | Query::Describe { pattern, .. }) = query;
    let mut variables = BTreeSet::new();
    let visited = super::root_scope::visit_scopes(query, |scope| {
        if let super::root_scope::Scope::Graph(NamedNodePattern::Variable(v)) = scope {
            variables.insert(v.as_str().to_owned());
        }
        Ok(())
    });
    let mut range = GraphRange {
        unbounded: visited.is_err(),
        ..Default::default()
    };
    for name in &variables {
        let mut walk = Walk {
            name,
            steps: 0,
            range: &mut range,
        };
        walk.pattern(pattern, None);
    }
    range
}

struct Walk<'a> {
    name: &'a str,
    steps: usize,
    range: &'a mut GraphRange,
}

impl Walk<'_> {
    fn is(&self, variable: &Variable) -> bool {
        variable.as_str() == self.name
    }

    fn step(&mut self) -> bool {
        self.steps += 1;
        self.range.unbounded |= self.steps > MAX_STEPS;
        !self.range.unbounded
    }

    /// `limit`: the names a solution of `pattern` must use to reach the answer.
    fn pattern(&mut self, pattern: &GP, limit: Option<&Names>) {
        if !self.step() {
            return;
        }
        match pattern {
            GP::Graph { name, inner } => {
                if matches!(name, NamedNodePattern::Variable(v) if self.is(v)) {
                    match limit {
                        Some(names) => self.range.graphs.extend(names.iter().cloned()),
                        None => self.range.unbounded = true,
                    }
                }
                self.pattern(inner, limit);
            }
            GP::Join { left, right } => {
                let (from_left, from_right) = match limit {
                    Some(_) => (None, None),
                    None => (self.names(left), self.names(right)),
                };
                self.pattern(left, limit.or(from_right.as_ref()));
                self.pattern(right, limit.or(from_left.as_ref()));
            }
            GP::Union { left, right } => {
                self.pattern(left, limit);
                self.pattern(right, limit);
            }
            GP::LeftJoin {
                left,
                right,
                expression,
            } => {
                let from_left = self.names(left);
                self.pattern(left, limit);
                self.pattern(right, from_left.as_ref());
                if let Some(expression) = expression {
                    self.expression(expression, from_left.as_ref());
                }
            }
            GP::Minus { left, right } => {
                let from_left = self.names(left);
                self.pattern(left, limit);
                self.pattern(right, from_left.as_ref());
            }
            GP::Filter { inner, expr }
            | GP::Extend {
                inner,
                expression: expr,
                ..
            } => {
                self.pattern(inner, limit);
                let bound = self.names(inner);
                self.expression(expr, bound.as_ref());
            }
            GP::OrderBy { inner, expression } => {
                self.pattern(inner, limit);
                let bound = self.names(inner);
                for OrderExpression::Asc(expr) | OrderExpression::Desc(expr) in expression {
                    self.expression(expr, bound.as_ref());
                }
            }
            GP::Group {
                inner,
                variables,
                aggregates,
            } => {
                self.pattern(
                    inner,
                    limit.filter(|_| variables.iter().any(|v| self.is(v))),
                );
                let bound = self.names(inner);
                for (_, aggregate) in aggregates {
                    if let AggregateExpression::FunctionCall { expr, .. } = aggregate {
                        self.expression(expr, bound.as_ref());
                    }
                }
            }
            GP::Project { inner, variables } => {
                self.pattern(
                    inner,
                    limit.filter(|_| variables.iter().any(|v| self.is(v))),
                );
            }
            GP::Distinct { inner } | GP::Reduced { inner } => self.pattern(inner, limit),
            GP::Slice { inner, .. } => self.pattern(inner, None),
            GP::Bgp { .. } | GP::Path { .. } | GP::Values { .. } => {}
            GP::Service { .. } => self.range.unbounded = true,
            #[cfg(feature = "shacl")]
            GP::Lateral { .. } => self.range.unbounded = true,
        }
    }

    /// `EXISTS` substitutes the row, so the row's own range bounds it.
    fn expression(&mut self, expression: &Expression, row: Option<&Names>) {
        if !self.step() {
            return;
        }
        match expression {
            Expression::Exists(pattern) => self.pattern(pattern, row),
            Expression::Or(a, b)
            | Expression::And(a, b)
            | Expression::Equal(a, b)
            | Expression::SameTerm(a, b)
            | Expression::Greater(a, b)
            | Expression::GreaterOrEqual(a, b)
            | Expression::Less(a, b)
            | Expression::LessOrEqual(a, b)
            | Expression::Add(a, b)
            | Expression::Subtract(a, b)
            | Expression::Multiply(a, b)
            | Expression::Divide(a, b) => {
                self.expression(a, row);
                self.expression(b, row);
            }
            Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                self.expression(a, row);
            }
            Expression::In(a, list) => {
                self.expression(a, row);
                for item in list {
                    self.expression(item, row);
                }
            }
            Expression::If(a, b, c) => {
                for part in [a, b, c] {
                    self.expression(part, row);
                }
            }
            Expression::FunctionCall(_, list) | Expression::Coalesce(list) => {
                for item in list {
                    self.expression(item, row);
                }
            }
            Expression::NamedNode(_)
            | Expression::Literal(_)
            | Expression::Variable(_)
            | Expression::Bound(_) => {}
        }
    }

    /// The names every solution of `pattern` binds the variable to one of, or
    /// `None` when some solution may leave it unbound or bind anything else.
    fn names(&mut self, pattern: &GP) -> Option<Names> {
        if !self.step() {
            return None;
        }
        match pattern {
            GP::Values {
                variables,
                bindings,
            } => {
                let column = variables.iter().position(|v| self.is(v))?;
                let mut names = Names::new();
                for row in bindings {
                    match row.get(column)? {
                        Some(GroundTerm::NamedNode(iri)) => {
                            names.insert(iri.as_str().to_owned());
                        }
                        // A literal names no graph; UNDEF names every graph.
                        Some(_) => {}
                        None => return None,
                    }
                }
                Some(names)
            }
            GP::Join { left, right } => match self.names(left) {
                Some(names) => Some(names),
                None => self.names(right),
            },
            GP::Union { left, right } => {
                let mut names = self.names(left)?;
                names.extend(self.names(right)?);
                Some(names)
            }
            GP::LeftJoin { left, .. } | GP::Minus { left, .. } => self.names(left),
            GP::Graph { inner, .. }
            | GP::Filter { inner, .. }
            | GP::Extend { inner, .. }
            | GP::OrderBy { inner, .. }
            | GP::Distinct { inner }
            | GP::Reduced { inner }
            | GP::Slice { inner, .. } => self.names(inner),
            GP::Project { inner, variables }
            | GP::Group {
                inner, variables, ..
            } if variables.iter().any(|v| self.is(v)) => self.names(inner),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(body: &str) -> GraphRange {
        let text = format!("SELECT * WHERE {{ {body} }}");
        graph_range(&spargebra::SparqlParser::new().parse_query(&text).unwrap())
    }

    #[test]
    fn a_range_is_exactly_what_values_lists_or_unbounded() {
        for (body, graphs) in [
            ("GRAPH <urn:a> { ?s ?p ?o }", ""),
            (
                "VALUES ?g { <urn:a> <urn:b> } GRAPH ?g { ?s ?p ?o }",
                "urn:a urn:b",
            ),
            (
                "GRAPH ?g { ?s ?p ?o } VALUES (?x ?g) { (1 <urn:a>) (2 \"b\") }",
                "urn:a",
            ),
            (
                "VALUES ?g { <urn:a> } OPTIONAL { GRAPH ?g { ?s ?p ?o } }",
                "urn:a",
            ),
            (
                "{ VALUES ?g { <urn:a> } } UNION { VALUES ?g { <urn:b> } } GRAPH ?g { ?s ?p ?o }",
                "urn:a urn:b",
            ),
            (
                "VALUES ?g { <urn:a> } FILTER EXISTS { GRAPH ?g { ?s ?p ?o } }",
                "urn:a",
            ),
            (
                "VALUES ?g { <urn:a> } VALUES ?h { <urn:b> } GRAPH ?g { ?s ?p ?o } GRAPH ?h { ?s ?p ?o }",
                "urn:a urn:b",
            ),
        ] {
            let expected = GraphRange {
                graphs: graphs.split_whitespace().map(Into::into).collect(),
                unbounded: false,
            };
            assert_eq!(range(body), expected, "{body}");
        }
        for body in [
            "GRAPH ?g { ?s ?p ?o }",
            "VALUES ?g { <urn:a> UNDEF } GRAPH ?g { ?s ?p ?o }",
            "VALUES ?g { <urn:a> } GRAPH ?h { ?s ?p ?o }",
            "{ VALUES ?g { <urn:a> } } UNION { ?g ?q ?r } GRAPH ?g { ?s ?p ?o }",
            "?x ?y ?z OPTIONAL { VALUES ?g { <urn:a> } } GRAPH ?g { ?s ?p ?o }",
            "VALUES ?g { <urn:a> } { ?x ?y ?z OPTIONAL { GRAPH ?g { ?s ?p ?o } } }",
            "VALUES ?g { <urn:a> } { SELECT ?s { GRAPH ?g { ?s ?p ?o } } }",
            "VALUES ?g { <urn:a> } { SELECT ?g { GRAPH ?g { ?s ?p ?o } } LIMIT 1 }",
        ] {
            assert!(range(body).unbounded, "{body}");
        }
    }

    #[test]
    fn a_long_join_chain_is_bounded_work() {
        let started = std::time::Instant::now();
        let body = "GRAPH ?g { ?s ?p ?o } ?a ?b ?c OPTIONAL { ?a ?b ?d } ".repeat(200);
        assert!(range(&body).unbounded);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
