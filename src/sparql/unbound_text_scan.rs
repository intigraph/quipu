//! Refuse a text scan over every graph before it runs.
//!
//! `GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "word")) }` names no subject,
//! predicate, object or graph, so it can only be answered by testing text in
//! every graph in turn. On a large store it runs until the query deadline and
//! then reports advice that was already true when it arrived. With
//! `[quipu.search] refuse_unbound_text_scans` on, the service gives that
//! advice at once. It is off by default: a small store answers such a query.
//!
//! The test is a whole-query shape, so it cannot misjudge a query that binds a
//! variable somewhere else. It refuses only when, under projection, ordering
//! and the like, the query is nothing but `GRAPH ?g` over patterns made only
//! of variables, plus a filter with a string test. Everything else runs:
//! - a join, `VALUES`, `UNION`, `OPTIONAL`, path or `EXISTS`, which may bind;
//! - `FROM NAMED`, `GRAPH <iri>`, or a string test on `?g`, which bound the
//!   graphs, and the default graph, which is one graph;
//! - a filter that fixes a variable: `?s = <iri>`, `sameTerm`, `IN`;
//! - a subselect whose `LIMIT` ends the scan before the filter.

use spargebra::Query;
use spargebra::algebra::{Expression, Function, GraphPattern as GP};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern, Variable};

use super::pattern_util::any_expression;
use crate::error::{Error, NARROW_TEXT_SCAN, Result};
use crate::store::Store;

/// Refuse `sparql` when the store's configuration asks for it and the query is
/// an unbound text scan. Parse errors are left to the evaluator.
pub(crate) fn check(store: &Store, sparql: &str) -> Result<()> {
    if !store.search_config().refuse_unbound_text_scans {
        return Ok(());
    }
    // Most queries never name a graph; do not parse those twice.
    if !sparql.to_ascii_lowercase().contains("graph") {
        return Ok(());
    }
    match crate::sparql_structure::parse_query(super::sparql_parser(), sparql)? {
        Ok(query) if is_unbound_text_scan(&query) => Err(Error::InvalidValue(format!(
            "query refused before it ran: it tests text in every graph with no subject, \
             predicate, object or graph bound — {NARROW_TEXT_SCAN} Otherwise bind one of them, \
             for example with GRAPH <iri>, FROM NAMED or VALUES, or turn off [quipu.search] \
             refuse_unbound_text_scans"
        ))),
        _ => Ok(()),
    }
}

fn is_unbound_text_scan(query: &Query) -> bool {
    let (Query::Select {
        pattern, dataset, ..
    }
    | Query::Ask {
        pattern, dataset, ..
    }
    | Query::Construct {
        pattern, dataset, ..
    }
    | Query::Describe {
        pattern, dataset, ..
    }) = query;
    if dataset.is_some() {
        return false;
    }
    let mut filters: Vec<&Expression> = Vec::new();
    let mut graph: Option<&Variable> = None;
    let mut at = pattern;
    loop {
        at = match at {
            GP::Project { inner, .. }
            | GP::Distinct { inner }
            | GP::Reduced { inner }
            | GP::OrderBy { inner, .. }
            | GP::Extend { inner, .. } => inner,
            GP::Filter { expr, inner } => {
                filters.push(expr);
                inner
            }
            // A filter above a LIMIT tests at most that many rows.
            GP::Slice { inner, .. } if filters.is_empty() => inner,
            // HAVING tests groups; only a filter below reads text per fact.
            GP::Group { inner, .. } => {
                filters.clear();
                inner
            }
            GP::Graph {
                name: NamedNodePattern::Variable(v),
                inner,
            } if graph.is_none() => {
                graph = Some(v);
                inner
            }
            GP::Bgp { patterns } => {
                return graph.is_some_and(|graph| {
                    !patterns.is_empty()
                        && patterns.iter().all(all_variables)
                        && filters.iter().any(|f| any_expression(f, &is_string_test))
                        && !filters.iter().any(|f| may_bind(f, graph))
                });
            }
            _ => return false,
        };
    }
}

fn all_variables(tp: &TriplePattern) -> bool {
    matches!(
        tp.subject,
        TermPattern::Variable(_) | TermPattern::BlankNode(_)
    ) && matches!(tp.predicate, NamedNodePattern::Variable(_))
        && matches!(
            tp.object,
            TermPattern::Variable(_) | TermPattern::BlankNode(_)
        )
}

fn is_string_test(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::FunctionCall(
            Function::Contains | Function::StrStarts | Function::StrEnds | Function::Regex,
            _
        )
    )
}

/// Whether a conjunct of `filter` can fix a variable or the set of graphs.
fn may_bind(filter: &Expression, graph: &Variable) -> bool {
    let reads = |e: &Expression, only: Option<&Variable>| {
        any_expression(
            e,
            &|e| matches!(e, Expression::Variable(v) if only.is_none_or(|o| o == v)),
        )
    };
    let fixes =
        |a: &Expression, b: &Expression| matches!(a, Expression::Variable(_)) && !reads(b, None);
    match filter {
        Expression::And(a, b) => may_bind(a, graph) || may_bind(b, graph),
        Expression::Equal(a, b) | Expression::SameTerm(a, b) => fixes(a, b) || fixes(b, a),
        Expression::In(a, list) => list.iter().all(|item| fixes(a, item)),
        Expression::Exists(_) => true,
        other => is_string_test(other) && reads(other, Some(graph)),
    }
}

#[cfg(test)]
#[path = "unbound_text_scan_tests.rs"]
mod tests;
