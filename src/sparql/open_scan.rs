//! Refuse an all-graph subject scan whose cost no `LIMIT` can bound.
//!
//! `GRAPH ?g { ?s ?p ?o } FILTER(CONTAINS(STR(?s), "x")) LIMIT 20` names no
//! graph, subject, predicate or object, so every fact of every named graph is
//! read before the filter can reject one. `LIMIT` caps matches, not facts
//! examined: with fewer matches than the limit the whole set is always read,
//! and the reader is held until the query deadline.
//!
//! The decision needs two facts, both exact:
//! - the **parsed algebra** has a filter that computes on the subject of a
//!   triple pattern with no constant term, under a `GRAPH` variable that
//!   nothing bounds (no `FROM NAMED`, `VALUES`, join or pinned variable);
//! - the named graphs that variable ranges hold more current facts than the
//!   existing intermediate-row budget (`[quipu.search] max_join_rows`, where
//!   `0` disables this check too). The count stops one past the budget.
//!
//! A store inside the budget is evaluated as before. Refusal is an error, never
//! a shorter answer. Only a caller that opts in through [`enforced`] is
//! checked; the native MCP query route does.
use std::cell::Cell;

use rusqlite::params;
use spargebra::Query;
use spargebra::algebra::{Expression, GraphPattern as GP};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};

use super::TemporalContext;
use crate::error::{Error, Result};
use crate::store::Store;

thread_local! {
    static ENFORCED: Cell<bool> = const { Cell::new(false) };
}

struct Restore(bool);
impl Drop for Restore {
    fn drop(&mut self) {
        ENFORCED.set(self.0);
    }
}

/// Run `work` with the check on or off for queries evaluated on this thread,
/// then restore the previous setting (also on unwind).
pub fn enforced<T>(on: bool, work: impl FnOnce() -> T) -> T {
    let _restore = Restore(ENFORCED.replace(on));
    work()
}

/// Refuse `query` when it is an unanchored all-graph subject scan over more
/// facts than `ctx.row_cap`. `ctx` must already carry the query's dataset.
pub(super) fn check(store: &Store, query: &Query, ctx: &TemporalContext) -> Result<()> {
    if !ENFORCED.get() || ctx.named_dataset.is_some() {
        return Ok(());
    }
    let Some(limit) = ctx.row_cap else {
        return Ok(());
    };
    let (Query::Select { pattern, .. }
    | Query::Ask { pattern, .. }
    | Query::Construct { pattern, .. }
    | Query::Describe { pattern, .. }) = query;
    if !scans_openly(pattern, None, &mut Vec::new()) {
        return Ok(());
    }
    if exceeds(store, ctx, limit)? {
        return Err(Error::UnanchoredScan { limit });
    }
    Ok(())
}

/// Do the graphs `GRAPH ?g` ranges hold more than `limit` current facts?
/// Reads at most `limit + 1` index entries in total.
fn exceeds(store: &Store, ctx: &TemporalContext, limit: usize) -> Result<bool> {
    let source = if !store.has_attachments() && super::graph_membership::current_g_index(store)? {
        "facts INDEXED BY idx_current_g"
    } else {
        store.facts_source()
    };
    let mut count = store.prepare(&format!(
        "SELECT COUNT(*) FROM (SELECT 1 FROM {source} \
         WHERE g = ?1 AND op = 1 AND valid_to IS NULL LIMIT ?2)"
    ))?;
    let mut remaining = i64::try_from(limit).unwrap_or(i64::MAX - 1);
    for graph in super::pattern::graph_var::candidates(store, ctx)? {
        for id in graph.ids {
            super::pattern_util::check_eval_budget(ctx, 0, 0)?;
            let held: i64 = count.query_row(params![id, remaining + 1], |row| row.get(0))?;
            if held > remaining {
                return Ok(true);
            }
            remaining -= held;
        }
    }
    Ok(false)
}

/// Is there a filter over an open all-graph pattern that computes on its
/// subject? Follows only positions evaluated without bindings from elsewhere:
/// a join partner, `OPTIONAL` body or `EXISTS` body may arrive anchored.
///
/// `graph` is the enclosing `GRAPH` variable; `pinned` holds the variables the
/// enclosing filters equate with a constant.
fn scans_openly<'a>(pattern: &'a GP, graph: Option<&'a str>, pinned: &mut Vec<&'a str>) -> bool {
    match pattern {
        GP::Filter { expr, inner } => {
            let outer = pinned.len();
            pins(expr, pinned);
            let found = filters_open_source(expr, inner, graph, pinned, &mut Vec::new())
                || scans_openly(inner, graph, pinned);
            pinned.truncate(outer);
            found
        }
        GP::Graph { name, inner } => scans_openly(inner, graph_variable(name), pinned),
        GP::Union { left, right } => {
            scans_openly(left, graph, pinned) || scans_openly(right, graph, pinned)
        }
        GP::LeftJoin { left, .. } | GP::Minus { left, .. } => scans_openly(left, graph, pinned),
        GP::Extend { inner, .. }
        | GP::OrderBy { inner, .. }
        | GP::Project { inner, .. }
        | GP::Distinct { inner }
        | GP::Reduced { inner }
        | GP::Slice { inner, .. }
        | GP::Group { inner, .. } => scans_openly(inner, graph, pinned),
        _ => false,
    }
}

/// Does `pattern`, the operand of a filter on `expr`, feed it an open scan
/// whose subject `expr` computes on? `binds` are the `BIND`s between the two.
fn filters_open_source<'a>(
    expr: &Expression,
    pattern: &'a GP,
    graph: Option<&'a str>,
    pinned: &[&str],
    binds: &mut Vec<(&'a str, &'a Expression)>,
) -> bool {
    match pattern {
        GP::Bgp { patterns } => graph.is_some_and(|graph| {
            !patterns.is_empty()
                && patterns.iter().all(is_open)
                && !pinned
                    .iter()
                    .any(|var| *var == graph || patterns.iter().any(|tp| mentions(tp, var)))
                && patterns.iter().any(|tp| {
                    variable(&tp.subject).is_some_and(|subject| computes_on(expr, subject, binds))
                })
        }),
        GP::Graph { name, inner } => {
            filters_open_source(expr, inner, graph_variable(name), pinned, binds)
        }
        GP::Extend {
            inner,
            variable,
            expression,
        } => {
            binds.push((variable.as_str(), expression));
            let found = filters_open_source(expr, inner, graph, pinned, binds);
            binds.pop();
            found
        }
        GP::Filter { expr: other, inner } => {
            let mut pinned = pinned.to_vec();
            pins(other, &mut pinned);
            filters_open_source(expr, inner, graph, &pinned, binds)
        }
        GP::Union { left, right } => {
            filters_open_source(expr, left, graph, pinned, binds)
                || filters_open_source(expr, right, graph, pinned, binds)
        }
        GP::LeftJoin { left, .. } | GP::Minus { left, .. } => {
            filters_open_source(expr, left, graph, pinned, binds)
        }
        // A subselect with its own LIMIT is a bounded source: not followed.
        GP::Project { inner, .. } | GP::Distinct { inner } | GP::Reduced { inner } => {
            filters_open_source(expr, inner, graph, pinned, binds)
        }
        _ => false,
    }
}

fn graph_variable(name: &NamedNodePattern) -> Option<&str> {
    match name {
        NamedNodePattern::Variable(v) => Some(v.as_str()),
        NamedNodePattern::NamedNode(_) => None,
    }
}

fn variable(term: &TermPattern) -> Option<&str> {
    if let TermPattern::Variable(v) = term {
        Some(v.as_str())
    } else {
        None
    }
}

/// No constant in any position, so no index narrows the pattern. A blank node
/// in a pattern is an unnamed variable.
fn is_open(tp: &TriplePattern) -> bool {
    let any = |t: &TermPattern| matches!(t, TermPattern::Variable(_) | TermPattern::BlankNode(_));
    any(&tp.subject) && any(&tp.object) && matches!(tp.predicate, NamedNodePattern::Variable(_))
}

fn mentions(tp: &TriplePattern, var: &str) -> bool {
    variable(&tp.subject) == Some(var)
        || variable(&tp.object) == Some(var)
        || graph_variable(&tp.predicate) == Some(var)
}

/// Variables a top-level conjunct equates with a constant or a constant list.
fn pins<'a>(expr: &'a Expression, out: &mut Vec<&'a str>) {
    let constant = |e: &Expression| matches!(e, Expression::NamedNode(_) | Expression::Literal(_));
    match expr {
        Expression::And(left, right) => {
            pins(left, out);
            pins(right, out);
        }
        Expression::Equal(a, b) | Expression::SameTerm(a, b) => match (a.as_ref(), b.as_ref()) {
            (Expression::Variable(v), c) | (c, Expression::Variable(v)) if constant(c) => {
                out.push(v.as_str());
            }
            _ => {}
        },
        Expression::In(value, list) if list.iter().all(constant) => {
            if let Expression::Variable(v) = value.as_ref() {
                out.push(v.as_str());
            }
        }
        _ => {}
    }
}

/// Does `expr` apply a function to `subject`, directly or through a `BIND`?
/// `EXISTS` is a pattern of its own and is not looked into.
fn computes_on(expr: &Expression, subject: &str, binds: &[(&str, &Expression)]) -> bool {
    // Outermost bind first, so each one is resolved against those before it.
    let bound = |name: &str| binds.iter().position(|(var, _)| *var == name);
    let below = |at: usize| binds.get(at + 1..).unwrap_or_default();
    match expr {
        Expression::FunctionCall(_, args) => args
            .iter()
            .any(|arg| reads(arg, subject, binds) || computes_on(arg, subject, binds)),
        Expression::Variable(v) => {
            bound(v.as_str()).is_some_and(|at| computes_on(binds[at].1, subject, below(at)))
        }
        other => operands(other)
            .into_iter()
            .any(|e| computes_on(e, subject, binds)),
    }
}

/// Does `expr` read `subject`, directly or through a `BIND`?
fn reads(expr: &Expression, subject: &str, binds: &[(&str, &Expression)]) -> bool {
    match expr {
        Expression::Variable(v) => {
            v.as_str() == subject
                || binds
                    .iter()
                    .position(|(var, _)| *var == v.as_str())
                    .is_some_and(|at| {
                        reads(
                            binds[at].1,
                            subject,
                            binds.get(at + 1..).unwrap_or_default(),
                        )
                    })
        }
        other => operands(other)
            .into_iter()
            .any(|e| reads(e, subject, binds)),
    }
}

fn operands(expr: &Expression) -> Vec<&Expression> {
    match expr {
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
        | Expression::Divide(a, b) => vec![a, b],
        Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => vec![a],
        Expression::In(value, list) => std::iter::once(value.as_ref()).chain(list).collect(),
        Expression::If(a, b, c) => vec![a, b, c],
        Expression::FunctionCall(_, args) | Expression::Coalesce(args) => args.iter().collect(),
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_)
        | Expression::Exists(_) => Vec::new(),
    }
}

#[cfg(test)]
#[path = "open_scan_tests.rs"]
mod tests;
