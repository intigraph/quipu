//! ROOT is a default graph, not a named graph. Reject its GRAPH spelling before
//! evaluation can skip an empty branch or turn an expression error into no rows.

use spargebra::Query;
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use spargebra::term::NamedNodePattern;

use crate::error::{Error, Result};

enum Node<'a> {
    Pattern(&'a GraphPattern),
    Expression(&'a Expression),
}

/// A place in the algebra that changes which graphs a pattern reads.
pub(crate) enum Scope<'a> {
    /// `GRAPH <iri>` or `GRAPH ?g`.
    Graph(&'a NamedNodePattern),
    /// `SERVICE`: reads another endpoint, not this store's graphs.
    Service,
}

pub(super) fn check(query: &Query) -> Result<()> {
    visit_scopes(query, |scope| {
        if let Scope::Graph(NamedNodePattern::NamedNode(iri)) = scope
            && iri.as_str() == crate::schema::ROOT_GRAPH_IRI
        {
            return Err(Error::InvalidValue(
                "urn:quipu:graph:root is the ROOT/default graph, not a named graph; \
                 omit the GRAPH clause to read ROOT, or use FROM <urn:quipu:graph:root>."
                    .into(),
            ));
        }
        Ok(())
    })
}

/// Call `visit` for every graph scope in the query, including inside
/// `EXISTS`, and refuse algebra the evaluator does not support.
// The LATERAL variant exists only when dependency features are unified by SHACL.
#[allow(clippy::match_wildcard_for_single_variants)]
pub(crate) fn visit_scopes<'a>(
    query: &'a Query,
    visit: impl FnMut(Scope<'a>) -> Result<()>,
) -> Result<()> {
    walk(query, visit, |_| Ok(()))
}

/// The HA profile has no qualified external index/model/function provider.
#[cfg(all(feature = "ha-read-profile", target_os = "linux"))]
pub(crate) fn refuse_custom_functions(query: &Query) -> Result<()> {
    walk(
        query,
        |_| Ok(()),
        |_| {
            Err(Error::CannotVerify(
                "HA read profile: external function/provider is unsupported".into(),
            ))
        },
    )
}

#[allow(clippy::match_wildcard_for_single_variants)]
fn walk<'a>(
    query: &'a Query,
    mut visit: impl FnMut(Scope<'a>) -> Result<()>,
    mut custom: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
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
                    visit(Scope::Graph(name))?;
                    pending.push(Node::Pattern(inner));
                }
                GraphPattern::Service { inner, .. } => {
                    visit(Scope::Service)?;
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
                                custom(iri.as_str())?;
                            }
                            pending.push(Node::Expression(expr));
                        }
                    }
                }
                GraphPattern::Project { inner, .. }
                | GraphPattern::Distinct { inner }
                | GraphPattern::Reduced { inner }
                | GraphPattern::Slice { inner, .. } => pending.push(Node::Pattern(inner)),
                GraphPattern::Bgp { .. }
                | GraphPattern::Path { .. }
                | GraphPattern::Values { .. } => {}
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
                        custom(iri.as_str())?;
                    }
                    pending.extend(args.iter().map(Node::Expression));
                }
                Expression::Coalesce(args) => {
                    pending.extend(args.iter().map(Node::Expression));
                }
                Expression::NamedNode(_)
                | Expression::Literal(_)
                | Expression::Variable(_)
                | Expression::Bound(_) => {}
            },
        }
    }
    Ok(())
}

/// Request fields a relay honours. Anything else could widen the dataset past
/// the admitted graphs or pin a read to relay-local transaction numbering.
pub const RELAY_QUERY_FIELDS: &[&str] = &[
    "query",
    "graph",
    "limit",
    "verbose",
    "row_labels",
    "_sparql_protocol",
];

/// Verify a local query against an explicit replica slice before evaluation.
///
/// # Errors
/// `InvalidValue` for a request field outside [`RELAY_QUERY_FIELDS`];
/// `CannotVerify` for implicit or unbounded datasets and external providers.
pub fn check_relay_scope(
    store: &crate::Store,
    input: &serde_json::Value,
    graphs: &[String],
) -> Result<()> {
    check_fields(input)?;
    if !store.attachments().is_empty() {
        return Err(Error::CannotVerify("query requires the primary".into()));
    }
    admitted_scope(store, input, graphs).map(|_| ())
}

/// Prove every graph a query can read lies inside `graphs` and return the
/// exact graphs it names. The caller owns the composition: any attachments
/// must already be limited to what `graphs` authorizes. `GRAPH ?g` is
/// admitted only when bounded by a non-empty `FROM NAMED` list, each of which
/// is itself admitted; `SERVICE`, `DESCRIBE`, dataset IRIs and an implicit
/// ROOT outside `graphs` refuse.
///
/// # Errors
/// As [`check_relay_scope`].
pub fn admitted_scope(
    store: &crate::Store,
    input: &serde_json::Value,
    graphs: &[String],
) -> Result<std::collections::BTreeSet<String>> {
    let refused = || Error::CannotVerify("query requires the primary".into());
    check_fields(input)?;
    let selected = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let admit = |iri: &str| {
        if graphs.iter().any(|g| g == iri) && !store.is_dataset(iri)? {
            selected.borrow_mut().insert(iri.to_owned());
            Ok(())
        } else {
            Err(refused())
        }
    };
    if let Some(graph) = input.get("graph") {
        admit(graph.as_str().ok_or_else(refused)?)?;
    }
    let text = input["query"].as_str().ok_or_else(refused)?;
    let parsed = crate::sparql_structure::parse_query(super::sparql_parser(), text)?
        .map_err(|_| refused())?;
    let dataset = match &parsed {
        Query::Select { dataset, .. }
        | Query::Ask { dataset, .. }
        | Query::Construct { dataset, .. } => dataset.as_ref(),
        Query::Describe { .. } => return Err(refused()),
    };
    if let Some(ds) = dataset {
        for iri in ds.default.iter().chain(ds.named.iter().flatten()) {
            admit(iri.as_str())?;
        }
    } else if input.get("graph").is_none() {
        admit(crate::schema::ROOT_GRAPH_IRI)?;
    }
    walk(
        &parsed,
        |scope| match scope {
            Scope::Graph(NamedNodePattern::NamedNode(iri)) => admit(iri.as_str()),
            Scope::Graph(NamedNodePattern::Variable(_))
                if dataset
                    .and_then(|d| d.named.as_ref())
                    .is_some_and(|v| !v.is_empty()) =>
            {
                Ok(())
            }
            _ => Err(refused()),
        },
        |_| Err(refused()),
    )?;
    Ok(selected.into_inner())
}

fn check_fields(input: &serde_json::Value) -> Result<()> {
    let fields = input
        .as_object()
        .ok_or_else(|| Error::CannotVerify("query requires the primary".into()))?;
    if let Some(field) = fields
        .keys()
        .find(|k| !RELAY_QUERY_FIELDS.contains(&k.as_str()))
    {
        return Err(Error::InvalidValue(format!(
            "relay does not accept request field '{field}'"
        )));
    }
    Ok(())
}
