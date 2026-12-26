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
use std::collections::{HashMap, HashSet};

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
    if !scans_openly(ctx, pattern, None, &mut Vec::new(), &mut Vec::new())? {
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

/// Walk each unanchored branch once. Keep filters and bindings on the path
/// to the source so nested filters share one dependency analysis per BGP.
/// Joins, OPTIONAL bodies and EXISTS may receive bindings from elsewhere.
fn scans_openly<'a>(
    ctx: &TemporalContext,
    pattern: &'a GP,
    graph: Option<&'a str>,
    path: &mut Vec<&'a GP>,
    pinned: &mut Vec<&'a str>,
) -> Result<bool> {
    super::pattern_util::check_eval_budget(ctx, 0, 0)?;
    match pattern {
        GP::Bgp { patterns } => match graph {
            Some(name) => filters_open_source(ctx, patterns, name, path, pinned),
            None => Ok(false),
        },
        GP::Filter { inner, .. } | GP::Extend { inner, .. } => {
            let outer = pinned.len();
            if let GP::Filter { expr, .. } = pattern {
                pins(ctx, expr, pinned)?;
            }
            path.push(pattern);
            let found = scans_openly(ctx, inner, graph, path, pinned);
            path.pop();
            pinned.truncate(outer);
            found
        }
        GP::Project { inner, variables } => {
            // Only projected names can carry outer pins into the subquery.
            // Keep the outer pins intact for sibling branches.
            let outer: HashSet<_> = pinned.iter().copied().collect();
            let mut visible = Vec::new();
            for v in variables {
                super::pattern_util::check_eval_budget(ctx, 0, 0)?;
                if outer.contains(v.as_str()) {
                    visible.push(v.as_str());
                }
            }
            path.push(pattern);
            let found = scans_openly(ctx, inner, graph, path, &mut visible);
            path.pop();
            found
        }
        GP::Graph { name, inner } => scans_openly(ctx, inner, graph_variable(name), path, pinned),
        GP::Union { left, right } => Ok(scans_openly(ctx, left, graph, path, pinned)?
            || scans_openly(ctx, right, graph, path, pinned)?),
        GP::LeftJoin { left: inner, .. }
        | GP::Minus { left: inner, .. }
        | GP::OrderBy { inner, .. }
        | GP::Slice {
            inner,
            length: None,
            ..
        }
        | GP::Distinct { inner }
        | GP::Reduced { inner } => scans_openly(ctx, inner, graph, path, pinned),
        // Filters above a finite slice or grouping do not test individual source facts.
        GP::Slice { inner, .. } | GP::Group { inner, .. } => {
            scans_openly(ctx, inner, graph, &mut Vec::new(), pinned)
        }
        _ => Ok(false),
    }
}

fn filters_open_source(
    ctx: &TemporalContext,
    patterns: &[TriplePattern],
    graph: &str,
    path: &[&GP],
    pinned: &[&str],
) -> Result<bool> {
    let Some(first) = path.iter().position(|p| matches!(p, GP::Filter { .. })) else {
        return Ok(false);
    };
    let pinned: HashSet<_> = pinned.iter().copied().collect();
    if pinned.contains(graph) {
        return Ok(false);
    }
    let mut binds = HashMap::new();
    for tp in patterns {
        super::pattern_util::check_eval_budget(ctx, 0, 0)?;
        if !is_open(tp)
            || [
                variable(&tp.subject),
                graph_variable(&tp.predicate),
                variable(&tp.object),
            ]
            .into_iter()
            .flatten()
            .any(|name| pinned.contains(name))
        {
            return Ok(false);
        }
        if let Some(name) = variable(&tp.subject) {
            binds.insert(
                name,
                Dependency {
                    reads: true,
                    computes: false,
                },
            );
        }
    }
    if binds.is_empty() {
        return Ok(false);
    }

    // Fold from source to filter. Resolve the RHS before replacing a name:
    // the outermost binding wins, and can still read the previous binding.
    for step in path[first..].iter().rev() {
        match step {
            GP::Project { variables, .. } => {
                // Rebuild from the projection list so each step costs only
                // its own width, even for deeply nested subqueries.
                let mut projected = HashMap::new();
                for v in variables {
                    super::pattern_util::check_eval_budget(ctx, 0, 0)?;
                    if let Some(&dep) = binds.get(v.as_str()) {
                        projected.insert(v.as_str(), dep);
                    }
                }
                binds = projected;
            }
            GP::Extend {
                variable,
                expression,
                ..
            } => {
                let dep = dependency(ctx, expression, &binds)?;
                binds.insert(variable.as_str(), dep);
            }
            GP::Filter { expr, .. } if dependency(ctx, expr, &binds)?.computes => {
                return Ok(true);
            }
            _ => {}
        }
    }
    Ok(false)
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

/// Variables a top-level conjunct equates with a constant or a constant list.
fn pins<'a>(ctx: &TemporalContext, expr: &'a Expression, out: &mut Vec<&'a str>) -> Result<()> {
    super::pattern_util::check_eval_budget(ctx, 0, 0)?;
    let constant = |e: &Expression| matches!(e, Expression::NamedNode(_) | Expression::Literal(_));
    match expr {
        Expression::And(left, right) => {
            pins(ctx, left, out)?;
            pins(ctx, right, out)?;
        }
        Expression::Equal(a, b) | Expression::SameTerm(a, b) => match (a.as_ref(), b.as_ref()) {
            (Expression::Variable(v), c) | (c, Expression::Variable(v)) if constant(c) => {
                out.push(v.as_str());
            }
            _ => {}
        },
        Expression::In(value, list) => {
            for item in list {
                super::pattern_util::check_eval_budget(ctx, 0, 0)?;
                if !constant(item) {
                    return Ok(());
                }
            }
            if let Expression::Variable(v) = value.as_ref() {
                out.push(v.as_str());
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct Dependency {
    reads: bool,
    computes: bool,
}

/// A function turns any subject read in its arguments into a computation.
/// Other operators only propagate the two facts. EXISTS is a separate pattern.
fn dependency(
    ctx: &TemporalContext,
    expr: &Expression,
    binds: &HashMap<&str, Dependency>,
) -> Result<Dependency> {
    super::pattern_util::check_eval_budget(ctx, 0, 0)?;
    #[cfg(test)]
    tests::visit();
    if let Expression::Variable(v) = expr {
        return Ok(binds.get(v.as_str()).copied().unwrap_or_default());
    }
    let mut dep = Dependency::default();
    for arg in operands(expr) {
        let child = dependency(ctx, arg, binds)?;
        dep.reads |= child.reads;
        dep.computes |= child.computes;
    }
    if matches!(expr, Expression::FunctionCall(..)) {
        dep.computes |= dep.reads;
    }
    Ok(dep)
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
