//! Evaluate `FILTER(?v IN (<a>, <b>))` as one bound lookup per constant.
//!
//! `?s a ?t . FILTER(?t IN (<A>, <B>))` read every `rdf:type` fact in scope and
//! discarded all but two classes. Under `GRAPH ?g` it did so once per graph, so
//! a small census over a store with many graphs spent its whole time budget.
//! `VALUES ?t { <A> <B> }` asks the same question with two bound lookups.
//!
//! This module gives the `IN` form that plan. Each distinct constant starts the
//! variable, and the caller evaluates the *whole* `Filter` again under every
//! seed. The full expression still judges every row, so a seed can only skip
//! rows the filter would have dropped.
//!
//! The rewrite is exact because:
//!
//! - only a top-level conjunct counts, never one under `||` or `!`;
//! - every list member is an IRI. `=` compares literals by VALUE (`1 = 1.0`),
//!   so a list with any literal or expression keeps the ordinary plan;
//! - constants are deduplicated by term, so `IN (<a>, <a>)` keeps each solution
//!   once. A solution binds the variable to one term, so the starts partition the
//!   solutions and their multiplicity is unchanged;
//! - each earlier conjunct must be unable to fail the query. `&&` reads left to
//!   right, so an earlier hard error (an invalid `REGEX`) has to surface;
//! - an IRI with several ids across attached layers is seeded only when the
//!   alias table of this connection maps all of them to one id. A scan binds
//!   through that table, so a layer id it does not know stays a layer id in the
//!   rows, even when main has interned the IRI since.
//!
//! It is also restricted to where a lookup per constant cannot cost more than
//! the scan it replaces: the variable must occur in the FIRST triple pattern,
//! whose subject is still unbound, and the list is bounded. A longer basic graph
//! pattern keeps its own planner when that planner could be driven by another
//! fixed object or by the resident read model.

use spargebra::algebra::{Expression, GraphPattern};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};

use super::bind_join::seed_safe_vars;
use super::pattern::eval_pattern_seeded;
use super::pattern_util::triple_pattern_vars;
use super::rdfs::is_rdf_type_pattern;
use super::{Bindings, TemporalContext};
use crate::{Result, Store, Value};

/// A longer list keeps one scan: past this, a lookup per constant in every
/// graph stops being obviously cheaper.
pub(super) const MAX_CONSTANTS: usize = 128;

/// The rows and variables of a `Filter` evaluated once per constant, or `None`
/// when the ordinary plan must run.
///
/// # Errors
/// Any error from evaluating the filter under a seed.
pub(super) fn try_eval(
    store: &Store,
    filter: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Option<(Vec<Bindings>, Vec<String>)>> {
    let GraphPattern::Filter { expr, inner } = filter else {
        return Ok(None);
    };
    let Some(starts) = starts(store, expr, inner, ctx, seed)? else {
        return Ok(None);
    };
    let mut rows = Vec::new();
    for bound in &starts {
        // The variable is bound now, so this cannot choose the same IN again.
        let (mut batch, _) = eval_pattern_seeded(store, filter, ctx, bound)?;
        // Each seeded GRAPH loop sees only its own share of the aggregate input.
        if ctx.grouped {
            super::pattern_util::check_eval_budget(ctx, 0, rows.len() + batch.len())?;
        }
        rows.append(&mut batch);
    }
    super::profile::choice("filter_in_lookups", starts.len(), Some(rows.len()));
    Ok(Some((rows, seed_safe_vars(inner))))
}

/// The starts that replace one scan of `inner`, one per distinct constant, or
/// `None` when the ordinary plan must run. An empty list means no constant can
/// match, so the filter has no solutions.
///
/// # Errors
/// [`crate::Error::Sqlite`] if a dictionary lookup fails.
pub(super) fn starts(
    store: &Store,
    expr: &Expression,
    inner: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Option<Vec<Bindings>>> {
    #[cfg(test)]
    if tests::disabled() {
        return Ok(None);
    }
    if ctx.row_limit.is_some() || ctx.materialization_cap.is_some() {
        return Ok(None);
    }
    let Some(first) = driving_pattern(inner, ctx, seed) else {
        return Ok(None);
    };
    let mut conjuncts = Vec::new();
    collect_conjuncts(expr, &mut conjuncts);
    for conjunct in conjuncts {
        if let Some((variable, iris)) = constant_list(conjunct)
            && !seed.contains_key(variable)
            && !binds_graph(inner, variable)
            && triple_pattern_vars(first).iter().any(|v| v == variable)
        {
            return per_constant(store, variable, &iris, seed);
        }
        if !cannot_fail(conjunct) {
            return Ok(None);
        }
    }
    Ok(None)
}

fn per_constant(
    store: &Store,
    variable: &str,
    iris: &[&str],
    seed: &Bindings,
) -> Result<Option<Vec<Bindings>>> {
    let mut ids = Vec::with_capacity(iris.len());
    for iri in iris {
        let aliases = store.lookup_all(iri)?;
        // Not in any dictionary in scope: no stored triple can hold it.
        let Some(&id) = aliases.first() else {
            continue;
        };
        if store.has_attachments() {
            for alias in &aliases {
                // Not `canonical_id`: it also sees an IRI main interned after
                // this connection opened, and the rows would not match the seed.
                if *alias != id && known_alias(store, *alias)? != Some(id) {
                    return Ok(None);
                }
            }
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let starts = ids.into_iter().map(|id| {
        let mut bound = seed.clone();
        bound.insert(variable.to_string(), Value::Ref(id));
        bound
    });
    Ok(Some(starts.collect()))
}

/// The id the connection's alias table maps `alias` to.
fn known_alias(store: &Store, alias: i64) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    Ok(store
        .prepare_cached("SELECT canonical_id FROM term_alias WHERE alias_id = ?1")?
        .query_row([alias], |row| row.get(0))
        .optional()?)
}

/// The first triple pattern of the BGP below any `GRAPH` wrappers, when seeding
/// one of its variables narrows the scan that drives the whole BGP.
fn driving_pattern<'a>(
    inner: &'a GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Option<&'a TriplePattern> {
    let mut inner = inner;
    let mut root = ctx.graph.is_root_default();
    while let GraphPattern::Graph { inner: next, .. } = inner {
        root = false;
        inner = next;
    }
    let GraphPattern::Bgp { patterns } = inner else {
        return None;
    };
    let (first, rest) = patterns.split_first()?;
    let unbound_subject = match &first.subject {
        TermPattern::Variable(v) => !seed.contains_key(v.as_str()),
        TermPattern::BlankNode(b) => !seed.contains_key(b.as_str()),
        _ => false,
    };
    let keeps_plan = rest.is_empty()
        || (patterns.iter().any(is_rdf_type_pattern)
            && (root
                || rest.iter().all(|p| {
                    matches!(
                        p.object,
                        TermPattern::Variable(_) | TermPattern::BlankNode(_)
                    )
                })));
    (unbound_subject && keeps_plan).then_some(first)
}

fn binds_graph(pattern: &GraphPattern, variable: &str) -> bool {
    let GraphPattern::Graph { name, inner } = pattern else {
        return false;
    };
    matches!(name, NamedNodePattern::Variable(v) if v.as_str() == variable)
        || binds_graph(inner, variable)
}

/// `?v IN (<a>, <b>, ...)` with nothing but IRIs in a bounded list.
fn constant_list(expr: &Expression) -> Option<(&str, Vec<&str>)> {
    let Expression::In(value, members) = expr else {
        return None;
    };
    let Expression::Variable(variable) = value.as_ref() else {
        return None;
    };
    if members.len() > MAX_CONSTANTS {
        return None;
    }
    let iris = members
        .iter()
        .map(|member| match member {
            Expression::NamedNode(iri) => Some(iri.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((variable.as_str(), iris))
}

/// Can evaluating this conjunct only answer true, false or a type error? A
/// function may instead fail the whole query, so anything else is refused.
fn cannot_fail(expr: &Expression) -> bool {
    match expr {
        Expression::Variable(_)
        | Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Bound(_) => true,
        Expression::And(a, b)
        | Expression::Or(a, b)
        | Expression::Equal(a, b)
        | Expression::SameTerm(a, b)
        | Expression::Less(a, b)
        | Expression::LessOrEqual(a, b)
        | Expression::Greater(a, b)
        | Expression::GreaterOrEqual(a, b) => cannot_fail(a) && cannot_fail(b),
        Expression::Not(a) => cannot_fail(a),
        Expression::In(a, members) => cannot_fail(a) && members.iter().all(cannot_fail),
        _ => false,
    }
}

fn collect_conjuncts<'a>(expr: &'a Expression, out: &mut Vec<&'a Expression>) {
    if let Expression::And(left, right) = expr {
        collect_conjuncts(left, out);
        collect_conjuncts(right, out);
    } else {
        out.push(expr);
    }
}

#[cfg(test)]
#[path = "filter_in_tests.rs"]
mod tests;
