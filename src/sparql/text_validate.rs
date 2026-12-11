//! Validate reserved text syntax before evaluation can skip or suppress errors.
use super::text_match::invalid;
use crate::{Error, Result};
use spargebra::Query;
use spargebra::algebra::{
    AggregateExpression, Expression, GraphPattern, OrderExpression, PropertyPathExpression as Path,
};
use spargebra::term::{GroundTerm, TermPattern};

enum Node<'a> {
    Pattern(&'a GraphPattern),
    Expression(&'a Expression),
}

pub(super) fn reserved(iri: &str) -> bool {
    matches!(iri, "urn:quipu:textMatch" | "urn:quipu:textScore")
}

fn reserved_value(iri: &str) -> Result<()> {
    if reserved(iri) {
        return Err(invalid(
            "reserved text IRIs are supported only as constant predicates",
        ));
    }
    Ok(())
}

pub(super) fn path_reserved(path: &Path) -> bool {
    match path {
        Path::NamedNode(n) => reserved(n.as_str()),
        Path::Reverse(p) | Path::ZeroOrMore(p) | Path::OneOrMore(p) | Path::ZeroOrOne(p) => {
            path_reserved(p)
        }
        Path::Sequence(a, b) | Path::Alternative(a, b) => path_reserved(a) || path_reserved(b),
        Path::NegatedPropertySet(nodes) => nodes.iter().any(|n| reserved(n.as_str())),
    }
}

#[allow(clippy::match_wildcard_for_single_variants)]
pub(super) fn check(query: &Query) -> Result<()> {
    let pattern = match query {
        Query::Select { pattern, .. }
        | Query::Ask { pattern, .. }
        | Query::Construct { pattern, .. }
        | Query::Describe { pattern, .. } => pattern,
    };
    let mut pending = vec![Node::Pattern(pattern)];
    while let Some(node) = pending.pop() {
        match node {
            Node::Pattern(pattern) => match pattern {
                GraphPattern::Graph { name, inner } => {
                    let _ = name;
                    pending.push(Node::Pattern(inner));
                }
                GraphPattern::Service { inner, .. } => {
                    if super::text_match::contains(inner) {
                        return Err(invalid("SERVICE is unsupported"));
                    }
                    pending.push(Node::Pattern(inner));
                }
                GraphPattern::Join { left, right }
                | GraphPattern::Union { left, right }
                | GraphPattern::Minus { left, right } => {
                    pending.extend([Node::Pattern(left), Node::Pattern(right)]);
                }
                GraphPattern::LeftJoin {
                    left,
                    right,
                    expression,
                } => {
                    pending.extend([Node::Pattern(left), Node::Pattern(right)]);
                    if let Some(expression) = expression {
                        pending.push(Node::Expression(expression));
                    }
                }
                GraphPattern::Filter { inner, expr }
                | GraphPattern::Extend {
                    inner,
                    expression: expr,
                    ..
                } => {
                    pending.extend([Node::Pattern(inner), Node::Expression(expr)]);
                }
                GraphPattern::OrderBy { inner, expression } => {
                    pending.push(Node::Pattern(inner));
                    for OrderExpression::Asc(expr) | OrderExpression::Desc(expr) in expression {
                        pending.push(Node::Expression(expr));
                    }
                }
                GraphPattern::Group {
                    inner, aggregates, ..
                } => {
                    pending.push(Node::Pattern(inner));
                    for (_, aggregate) in aggregates {
                        if let AggregateExpression::FunctionCall { name, expr, .. } = aggregate {
                            if let spargebra::algebra::AggregateFunction::Custom(iri) = name {
                                reserved_value(iri.as_str())?;
                            }
                            pending.push(Node::Expression(expr));
                        }
                    }
                }
                GraphPattern::Project { inner, .. }
                | GraphPattern::Distinct { inner }
                | GraphPattern::Reduced { inner }
                | GraphPattern::Slice { inner, .. } => pending.push(Node::Pattern(inner)),
                GraphPattern::Bgp { patterns } => {
                    for tp in patterns {
                        for term in [&tp.subject, &tp.object] {
                            if let TermPattern::NamedNode(n) = term {
                                reserved_value(n.as_str())?;
                            }
                        }
                    }
                }
                GraphPattern::Path { path, .. } => {
                    if path_reserved(path) {
                        return Err(invalid(
                            "property paths over reserved text predicates are unsupported",
                        ));
                    }
                }
                GraphPattern::Values { bindings, .. } => {
                    for term in bindings.iter().flatten().flatten() {
                        if let GroundTerm::NamedNode(n) = term {
                            reserved_value(n.as_str())?;
                        }
                    }
                }
                // Dependency feature unification can add LATERAL, which the
                // evaluator does not support. Refuse unknown algebra before
                // an empty branch can hide it, on every feature surface.
                #[allow(unreachable_patterns)]
                other => {
                    return Err(Error::InvalidValue(format!(
                        "unsupported graph pattern: {other:?}"
                    )));
                }
            },
            Node::Expression(expression) => match expression {
                Expression::Exists(pattern) => pending.push(Node::Pattern(pattern)),
                Expression::Or(left, right)
                | Expression::And(left, right)
                | Expression::Equal(left, right)
                | Expression::SameTerm(left, right)
                | Expression::Greater(left, right)
                | Expression::GreaterOrEqual(left, right)
                | Expression::Less(left, right)
                | Expression::LessOrEqual(left, right)
                | Expression::Add(left, right)
                | Expression::Subtract(left, right)
                | Expression::Multiply(left, right)
                | Expression::Divide(left, right) => {
                    pending.extend([Node::Expression(left), Node::Expression(right)]);
                }
                Expression::UnaryPlus(inner)
                | Expression::UnaryMinus(inner)
                | Expression::Not(inner) => {
                    pending.push(Node::Expression(inner));
                }
                Expression::In(left, candidates) => {
                    pending.push(Node::Expression(left));
                    pending.extend(candidates.iter().map(Node::Expression));
                }
                Expression::If(condition, yes, no) => {
                    pending.extend([
                        Node::Expression(condition),
                        Node::Expression(yes),
                        Node::Expression(no),
                    ]);
                }
                Expression::FunctionCall(function, args) => {
                    if let spargebra::algebra::Function::Custom(iri) = function {
                        reserved_value(iri.as_str())?;
                    }
                    pending.extend(args.iter().map(Node::Expression));
                }
                Expression::Coalesce(args) => {
                    pending.extend(args.iter().map(Node::Expression));
                }
                Expression::NamedNode(n) => reserved_value(n.as_str())?,
                Expression::Literal(_) | Expression::Variable(_) | Expression::Bound(_) => {}
            },
        }
    }
    Ok(())
}
