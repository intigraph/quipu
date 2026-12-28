//! Bind join for `VALUES` (aegis-roth88).
//!
//! The ordinary `Join` arm evaluates both operands independently under the same
//! seed and hash-joins the results. For `VALUES ?s { … } GRAPH <g> { ?s ?p ?o }`
//! that evaluates `?s ?p ?o` with `?s` UNBOUND — a scan of the whole graph — and
//! only the join throws the rest away. Measured on the full seeds board
//! (726,012 triples): 40 subjects through `VALUES` took 3.4–5.3 s, while the
//! same 40 as a `UNION` of bound patterns took 0.007 s, with identical rows.
//!
//! A bind join instead evaluates the other operand once per `VALUES` row,
//! SEEDED with that row, so a bound `?s` reaches the leaf as a subject lookup.
//!
//! Seeding is substitution, and substitution only equals join semantics for
//! operands that cannot observe a variable before it is joined: BGPs, `GRAPH`
//! around them, and joins of those. A join distributes over `UNION`, so a
//! `UNION` of them is as safe, but one branch the row does not narrow would be
//! scanned once per row: `UNION` is admitted only where every branch is a
//! subject lookup ([`subject_bind_vars`]), together with
//! `BIND(<constant> AS ?v)`, which reads no binding. `OPTIONAL` with a filter, `MINUS`, `FILTER`,
//! subqueries and paths can — a filter that sees `?x` bound by substitution
//! answers differently from one evaluated bottom-up — so they keep the hash join.

use spargebra::algebra::{Expression, GraphPattern};
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern, TriplePattern, Variable};

use crate::error::Result;
use crate::store::Store;

use super::pattern::eval_pattern_seeded;
use super::pattern_util::{check_eval_budget, triple_pattern_vars};
use super::values::eval_values;
use super::{Bindings, TemporalContext};

/// Above this many `VALUES` rows, one seeded evaluation per row stops being
/// obviously cheaper than one scan plus a hash join, so the hash join is kept.
pub(crate) const BIND_JOIN_MAX_ROWS: usize = 1024;

/// Whether substituting bindings into `pattern` is the same as joining with it.
pub(crate) fn seed_safe(pattern: &GraphPattern) -> bool {
    match pattern {
        GraphPattern::Bgp { .. } => true,
        GraphPattern::Graph { inner, .. } => seed_safe(inner),
        GraphPattern::Join { left, right } => seed_safe(left) && seed_safe(right),
        _ => false,
    }
}

/// The variables `pattern` binds, in the order its evaluation reports them.
/// Only called on [`seed_safe`] patterns; needed when the `VALUES` table is
/// empty and nothing is evaluated, so the projection header is unchanged.
pub(super) fn seed_safe_vars(pattern: &GraphPattern) -> Vec<String> {
    let mut vars: Vec<String> = Vec::new();
    match pattern {
        GraphPattern::Bgp { patterns } => {
            for tp in patterns {
                for v in triple_pattern_vars(tp) {
                    push_unique(&mut vars, v);
                }
            }
        }
        GraphPattern::Graph { name, inner } => {
            for v in seed_safe_vars(inner) {
                push_unique(&mut vars, v);
            }
            if let NamedNodePattern::Variable(g) = name {
                push_unique(&mut vars, g.as_str().to_string());
            }
        }
        GraphPattern::Join { left, right } => {
            for v in seed_safe_vars(left)
                .into_iter()
                .chain(seed_safe_vars(right))
            {
                push_unique(&mut vars, v);
            }
        }
        _ => {}
    }
    vars
}

fn push_unique(vars: &mut Vec<String>, v: String) {
    if !vars.contains(&v) {
        vars.push(v);
    }
}

/// The `VALUES` table of a join operand, when that operand is one.
type ValuesTable<'a> = (&'a [Variable], &'a [Vec<Option<GroundTerm>>]);

fn as_values(pattern: &GraphPattern) -> Option<ValuesTable<'_>> {
    match pattern {
        GraphPattern::Values {
            variables,
            bindings,
        } => Some((variables, bindings)),
        _ => None,
    }
}

/// Evaluate `left JOIN right` as a bind join when one side is a small `VALUES`
/// table and the other is [`seed_safe`], or is a `UNION` the table turns into
/// subject lookups. `None` means "not applicable": the caller keeps its hash
/// join, so this can only ever narrow evaluation.
pub(crate) fn try_values_bind_join(
    store: &Store,
    left: &GraphPattern,
    right: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Option<(Vec<Bindings>, Vec<String>)>> {
    let (values_left, (variables, bindings), other) = match (as_values(left), as_values(right)) {
        (Some(v), None) => (true, v, right),
        (None, Some(v)) => (false, v, left),
        _ => return Ok(None),
    };
    if bindings.len() > BIND_JOIN_MAX_ROWS {
        return Ok(None);
    }

    let (value_rows, value_vars) = eval_values(store, variables, bindings, seed)?;
    let mut other_vars = None;
    if !seed_safe(other) {
        let max = SUBJECT_BIND_MAX_ROWS;
        other_vars = subject_bind_vars(store, other, ctx, seed, &value_rows, &value_vars, max)?;
        if other_vars.is_none() {
            return Ok(None);
        }
    }
    // Join operands never carry a pushed-down row cap (limit_pushdown_safe
    // rejects joins), but a per-row cap would be wrong here, so clear it.
    let row_ctx = TemporalContext {
        row_limit: None,
        ..ctx.clone()
    };
    let mut rows = Vec::new();
    for (i, row) in value_rows.iter().enumerate() {
        check_eval_budget(ctx, i, rows.len())?;
        // The seed already carries the VALUES row, so every result row is the
        // join of that row with a compatible solution of `other`.
        let (mut found, vars) = eval_pattern_seeded(store, other, &row_ctx, row)?;
        rows.append(&mut found);
        other_vars.get_or_insert(vars);
    }
    let other_vars = other_vars.unwrap_or_else(|| seed_safe_vars(other));

    // Header order matches the hash-join arm: left operand's variables first.
    let (first, second) = if values_left {
        (value_vars, other_vars)
    } else {
        (other_vars, value_vars)
    };
    let mut vars = first;
    for v in second {
        push_unique(&mut vars, v);
    }
    Ok(Some((rows, vars)))
}

/// A selected relation may drive indexed metadata lookups without scanning the
/// unrelated right relation. This is a finite work bound, not a result limit.
pub(crate) const SUBJECT_BIND_MAX_ROWS: usize = 16_384;

// These wrappers cannot observe substitution; other expressions deliberately
// decline. `graph_vars` counts the variable GRAPHs: each is one lookup per
// named graph, which the caller bounds. One inside another would square that,
// so it declines. Keep this separate from the broader VALUES planner.
fn subject_lookup_patterns<'a>(
    pattern: &'a GraphPattern,
    triples: &mut Vec<&'a TriplePattern>,
    variables: &mut Vec<String>,
    constants: &mut Vec<&'a Variable>,
    graph_vars: &mut usize,
) -> bool {
    match pattern {
        GraphPattern::Bgp { patterns } => {
            for triple in patterns {
                triples.push(triple);
                for variable in triple_pattern_vars(triple) {
                    push_unique(variables, variable);
                }
            }
            true
        }
        GraphPattern::Graph {
            name: NamedNodePattern::NamedNode(_),
            inner,
        } => subject_lookup_patterns(inner, triples, variables, constants, graph_vars),
        // The GRAPH arm ranges only the graph a seeded ?g names, and drops the
        // row when it names none, exactly as joining on ?g afterwards does.
        GraphPattern::Graph {
            name: NamedNodePattern::Variable(graph),
            inner,
        } => {
            let outside = *graph_vars;
            let ok = subject_lookup_patterns(inner, triples, variables, constants, graph_vars)
                && *graph_vars == outside;
            push_unique(variables, graph.as_str().to_string());
            *graph_vars += 1;
            ok
        }
        GraphPattern::Union { left, right } => {
            subject_lookup_patterns(left, triples, variables, constants, graph_vars)
                && subject_lookup_patterns(right, triples, variables, constants, graph_vars)
        }
        // `{ ?item q:blockedOn ?t . BIND("blocks" AS ?relation) }` (aegis-xacr):
        // a constant reads no binding, so seeding cannot change its value.
        // Seeded Extend overwrites the variable where the bottom-up join would
        // drop a conflicting row, so the caller refuses a left row that binds it.
        GraphPattern::Extend {
            inner,
            variable,
            expression: Expression::Literal(_) | Expression::NamedNode(_),
        } => {
            let ok = subject_lookup_patterns(inner, triples, variables, constants, graph_vars);
            push_unique(variables, variable.as_str().to_string());
            constants.push(variable);
            ok
        }
        _ => false,
    }
}

/// Bind a plain BGP or GRAPH/UNION thereof to a left relation. Every right
/// subject must be constant or bound in every input row, and at least one must
/// be newly supplied by the left operand. A row that binds one to a literal or
/// an unknown IRI is a probe that ends at once (`binds_no_node`); declining for
/// it evaluated the right side unbound, a scan of the whole graph. FILTER, OPTIONAL, MINUS,
/// paths and subqueries keep bottom-up evaluation, as does a variable GRAPH
/// over more named graphs than the row bound leaves lookups for.
///
/// Only expression-free BGP substitution is used: no expression gains visibility of bindings
/// that it would not have in the ordinary join. The one expression admitted is
/// `BIND(<constant> AS ?v)` over such a pattern, which reads no binding at all. Multiplicity is retained by
/// evaluating once for every left row, including duplicates.
pub(crate) fn try_subject_bind_join(
    store: &Store,
    right: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
    left_rows: &[Bindings],
    left_vars: &[String],
) -> Result<Option<(Vec<Bindings>, Vec<String>)>> {
    let Some(vars) = subject_bind_vars(
        store,
        right,
        ctx,
        seed,
        left_rows,
        left_vars,
        SUBJECT_BIND_MAX_ROWS,
    )?
    else {
        return Ok(None);
    };
    if left_rows.is_empty() {
        return Ok(Some((Vec::new(), vars)));
    }
    let row_ctx = TemporalContext {
        row_limit: None,
        ..ctx.clone()
    };
    let mut rows = Vec::new();
    for (i, row) in left_rows.iter().enumerate() {
        check_eval_budget(ctx, i, rows.len())?;
        let (mut found, _) = eval_pattern_seeded(store, right, &row_ctx, row)?;
        rows.append(&mut found);
        check_eval_budget(ctx, i, rows.len())?;
    }
    Ok(Some((rows, vars)))
}

/// Left rows above which OPTIONAL keeps one right-side scan (aegis-xacr).
///
/// A seeded probe is a bound-subject lookup (~0.1ms); one scan of a common
/// predicate over the production Seeds graph is ~0.05-0.3s. Past this many
/// left rows the per-row probes cost more than the scan the keyed probe in
/// `left_join` was built for (OPTIONAL over a whole board, aegis-d8c).
pub(crate) const LEFT_BIND_MAX_ROWS: usize = 2_048;

/// OPTIONAL over a plain BGP, probed once per left row (aegis-xacr).
///
/// The `LeftJoin` arm evaluated its right side with only the OUTER seed, so
/// `?item seed:priority 0 . OPTIONAL { ?item s:agent ?owner }` materialised
/// all 45,772 agent facts of the 2026-10-14 production Seeds graph to pair
/// with 105 left rows, and the Brief's twenty-seed hydration scanned seven
/// such predicates. Under the same guard as the subject bind join, each left
/// row's seeded right rows are exactly its compatible right solutions, and
/// `left_join` over that single row applies the OPTIONAL expression and keeps
/// an unmatched row exactly as the full evaluation would.
pub(crate) fn try_subject_bind_left_join(
    store: &Store,
    right: &GraphPattern,
    expression: Option<&spargebra::algebra::Expression>,
    ctx: &TemporalContext,
    seed: &Bindings,
    left_rows: &[Bindings],
    left_vars: &[String],
) -> Result<Option<(Vec<Bindings>, Vec<String>)>> {
    let Some(vars) = subject_bind_vars(
        store,
        right,
        ctx,
        seed,
        left_rows,
        left_vars,
        LEFT_BIND_MAX_ROWS,
    )?
    else {
        return Ok(None);
    };
    if left_rows.is_empty() {
        let mut all = left_vars.to_vec();
        for v in vars {
            push_unique(&mut all, v);
        }
        return Ok(Some((Vec::new(), all)));
    }
    let row_ctx = TemporalContext {
        row_limit: None,
        ..ctx.clone()
    };
    let mut rows = Vec::new();
    for (i, row) in left_rows.iter().enumerate() {
        check_eval_budget(ctx, i, rows.len())?;
        let (found, _) = eval_pattern_seeded(store, right, &row_ctx, row)?;
        let joined =
            super::left_join::left_join(store, ctx, std::slice::from_ref(row), &found, expression)?;
        rows.extend(joined);
        check_eval_budget(ctx, i, rows.len())?;
    }
    // Same variable order as the LeftJoin arm: left first, then the right's new ones.
    let mut all = left_vars.to_vec();
    for v in vars {
        push_unique(&mut all, v);
    }
    Ok(Some((rows, all)))
}

// Exclude root subclass expansion, multi-pattern BGP reordering and variable
// graphs. The caller has already checked the constant extensions.
fn named_edges(pattern: &GraphPattern, named: bool) -> bool {
    match pattern {
        GraphPattern::Bgp { patterns } => named && patterns.len() == 1,
        GraphPattern::Graph {
            name: NamedNodePattern::NamedNode(_),
            inner,
        } => named_edges(inner, true),
        GraphPattern::Union { left, right } => {
            named_edges(left, named) && named_edges(right, named)
        }
        GraphPattern::Extend { inner, .. } => named_edges(inner, named),
        _ => false,
    }
}

/// The subject bind guard shared by `VALUES`, Join and OPTIONAL: the right
/// side's variables when it may be probed per left row, else `None`. An empty left
/// relation passes (the caller answers it without probing).
fn subject_bind_vars(
    store: &Store,
    right: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
    left_rows: &[Bindings],
    left_vars: &[String],
    max_rows: usize,
) -> Result<Option<Vec<String>>> {
    let mut patterns = Vec::new();
    let mut vars = Vec::new();
    let mut constants = Vec::new();
    let mut graph_vars = 0;
    if !subject_lookup_patterns(
        right,
        &mut patterns,
        &mut vars,
        &mut constants,
        &mut graph_vars,
    ) {
        return Ok(None);
    }
    if left_rows.len() > max_rows {
        return Ok(None);
    }
    for variable in constants {
        let name = variable.as_str();
        if seed.contains_key(name) || left_rows.iter().any(|row| row.contains_key(name)) {
            return Ok(None);
        }
    }
    if left_rows.is_empty() {
        return Ok(Some(vars));
    }
    // A small historical page may instead bind the object of every
    // edge. Keep the ordinary leaf (including graph and interval checks)
    // so stores without the reverse index retain their SQL fallback.
    if ctx.as_of_tx.is_some() && left_rows.len() <= 64 && named_edges(right, false) {
        let mut reverse = true;
        for triple in &patterns {
            let (
                TermPattern::Variable(subject),
                NamedNodePattern::NamedNode(_),
                TermPattern::Variable(object),
            ) = (&triple.subject, &triple.predicate, &triple.object)
            else {
                reverse = false;
                break;
            };
            let name = object.as_str();
            if seed.contains_key(name)
                || !left_vars.iter().any(|v| v == name)
                || ["_provider", "_trust", "_freshness"].contains(&name)
                || left_rows.iter().any(|row| {
                    row.contains_key(subject.as_str())
                        || !matches!(row.get(name), Some(crate::Value::Ref(id)) if *id > 0)
                })
            {
                reverse = false;
                break;
            }
        }
        if reverse {
            check_eval_budget(ctx, 0, 0)?;
            super::profile::choice("historical_object_bind", left_rows.len(), None);
            return Ok(Some(vars));
        }
    }
    let mut newly_bound_subject = false;
    for pattern in patterns {
        match &pattern.subject {
            TermPattern::NamedNode(_) => {}
            TermPattern::Variable(variable) => {
                let name = variable.as_str();
                for (i, row) in left_rows.iter().enumerate() {
                    // Preparation is inside the same deadline as execution.
                    check_eval_budget(ctx, i, 0)?;
                    if !row.contains_key(name) {
                        return Ok(None);
                    }
                }
                newly_bound_subject |=
                    !seed.contains_key(name) && left_vars.iter().any(|v| v == name);
            }
            _ => return Ok(None),
        }
    }
    if !newly_bound_subject {
        return Ok(None);
    }
    if graph_vars > 0 {
        let graphs = super::pattern::graph_var::shared_candidates(store, ctx)?.len();
        let lookups = left_rows.len().saturating_mul(graph_vars * graphs);
        if lookups > max_rows {
            super::profile::choice("subject_bind_graph_limit", lookups, None);
            return Ok(None);
        }
    }
    Ok(Some(vars))
}
