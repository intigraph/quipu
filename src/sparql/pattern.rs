//! SPARQL algebra evaluation — joins, FILTER, projection, GRAPH scoping.
//!
//! The leaf of the evaluator (BGP and single-triple-pattern matching against
//! the fact store) lives in [`super::triple`]; this module is the algebra over
//! the rows those leaves produce.

use spargebra::algebra::GraphPattern;
use spargebra::algebra::PropertyPathExpression;
use spargebra::term::{NamedNodePattern, TermPattern};

use crate::error::{Error, Result};
use crate::store::Store;
use crate::types::Value;

use super::bind_join::try_values_bind_join;
use super::filter::eval_filter;
use super::triple::eval_bgp as eval_bgp_inner;
use super::values::eval_values;
use super::{Bindings, GraphScope, TemporalContext};

mod entry;
mod graph_join;
mod graph_pace;
pub(crate) mod graph_var;

pub(crate) use entry::limit_pushdown_safe;
use entry::ordered_limit_safe;
pub use entry::{eval_pattern, eval_pattern_result_limited, eval_pattern_seeded};

fn eval_pattern_seeded_inner(
    store: &Store,
    pattern: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<(Vec<Bindings>, Vec<String>)> {
    // Deadline check between operators. The SQLite progress
    // handler stops a grinding statement; this stops the Rust-side plan —
    // every operator recurses through here, so a multi-join over huge
    // intermediate rows cannot outlive the budget by more than one operator.
    // The zeros are placeholders: `query_temporal` rewrites any past-deadline
    // failure with the real elapsed/limit.
    super::cancellation::check()?;
    if ctx.deadline.is_some_and(|dl| dl.passed()) {
        return Err(crate::error::Error::QueryTimeout {
            elapsed_ms: 0,
            limit_ms: 0,
        });
    }
    match pattern {
        GraphPattern::Bgp { patterns } => eval_bgp_inner(store, patterns, ctx, seed),

        // quipu #51: `VALUES` is an inline relation — a literal table of rows.
        // It is a leaf like a BGP, so it merges with the seed and joins with
        // the surrounding group through the ordinary Join/LeftJoin arms.
        GraphPattern::Values {
            variables,
            bindings,
        } => eval_values(store, variables, bindings, seed),

        GraphPattern::Join { left, right } => {
            if let Some(done) = super::filter_join::try_eval(store, left, right, ctx, seed)? {
                return Ok(done);
            }
            // aegis-roth88: a small VALUES table seeds the other side per row.
            if let Some(done) = try_values_bind_join(store, left, right, ctx, seed)? {
                return Ok(done);
            }
            if let Some(done) = graph_join::try_eval(store, left, right, ctx, seed)? {
                return Ok(done);
            }
            let (left_rows, left_vars) = eval_pattern_seeded(store, left, ctx, seed)?;
            let (joined, right_vars) = match super::bind_join::try_subject_bind_join(
                store, right, ctx, seed, &left_rows, &left_vars,
            )? {
                Some(bound) => bound,
                None => {
                    let (right_rows, right_vars) = eval_pattern_seeded(store, right, ctx, seed)?;
                    (join_rows(&left_rows, &right_rows, ctx)?, right_vars)
                }
            };
            let mut vars = left_vars;
            for v in right_vars {
                if !vars.contains(&v) {
                    vars.push(v);
                }
            }
            Ok((joined, vars))
        }

        GraphPattern::Filter { expr, inner } => {
            // `?v IN (<a>, <b>)` over an unbound scan is one lookup per IRI.
            if let Some(done) = super::filter_in::try_eval(store, pattern, ctx, seed)? {
                return Ok(done);
            }
            // aegis-o3l46b: seed `?v` from a top-level `FILTER(?v = <iri>)`.
            let pushed = super::filter_pushdown::seed_iri_equalities(store, expr, inner, seed)?;
            let inner_seed = pushed.as_ref().unwrap_or(seed);
            // aegis-tl2q4j: narrow the scan by the filter's string tests.
            let narrowed = super::string_pushdown::narrowed(expr, inner, inner_seed, ctx);
            let inner_ctx = narrowed.as_ref().unwrap_or(ctx);
            let graph_narrowed = super::graph_filter::narrowed(store, expr, inner, inner_ctx)?;
            let inner_ctx = graph_narrowed.as_ref().unwrap_or(inner_ctx);
            let (rows, vars) = match super::status_pushdown::candidates(
                store, expr, inner, inner_ctx, inner_seed,
            )? {
                Some(candidates) => {
                    super::profile::choice("filter_status_candidates", 1, Some(candidates.0.len()));
                    candidates
                }
                // aegis-xacr: scan the pattern the filter can judge first.
                None => {
                    match super::literal_exclusion::candidates(
                        store, expr, inner, inner_ctx, inner_seed,
                    )? {
                        Some(candidates) => {
                            super::profile::choice(
                                "filter_literal_exclusion",
                                1,
                                Some(candidates.0.len()),
                            );
                            candidates
                        }
                        None => match super::filter_drive::try_eval(
                            store, expr, inner, inner_ctx, inner_seed,
                        )? {
                            Some(driven) => {
                                super::profile::choice("filter_driven", 1, Some(driven.0.len()));
                                driven
                            }
                            None => {
                                let done =
                                    eval_pattern_seeded(store, inner, inner_ctx, inner_seed)?;
                                super::profile::choice("filter_recursive", 1, Some(done.0.len()));
                                done
                            }
                        },
                    }
                }
            };
            let candidates = rows.len();
            let mut filtered = Vec::with_capacity(rows.len());
            for (i, row) in rows.into_iter().enumerate() {
                // A pure-Rust filter over pre-materialized rows touches
                // neither SQLite (no progress handler) nor another operator
                // (no entry check) — poll the deadline in-loop, cheaply.
                if i % 1024 == 0 {
                    super::cancellation::check()?;
                }
                if i % 1024 == 0 && ctx.deadline.is_some_and(|dl| dl.passed()) {
                    return Err(crate::error::Error::QueryTimeout {
                        elapsed_ms: 0,
                        limit_ms: 0,
                    });
                }
                if eval_filter(store, expr, &row, ctx)? {
                    filtered.push(row);
                }
            }
            super::profile::choice("filter_output", candidates, Some(filtered.len()));
            Ok((filtered, vars))
        }

        GraphPattern::Project { inner, variables } => {
            let mut var_names: Vec<String> =
                variables.iter().map(|v| v.as_str().to_string()).collect();
            // A subquery is a projection boundary: outer bindings for variables
            // it does not project are not visible inside it. Retaining them here
            // incorrectly correlated a local `?g` with an enclosing GRAPH ?g.
            let projected_seed = seed
                .iter()
                .filter(|(name, _)| var_names.contains(name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            if let Some(result) =
                super::substring_project::try_eval(store, inner, &var_names, ctx, &projected_seed)?
            {
                return Ok(result);
            }
            let (rows, _) = eval_pattern_seeded(store, inner, ctx, &projected_seed)?;
            // SERVICE provenance is response metadata, not a query variable the
            // remote graph pattern must explicitly project. Preserve it through
            // the outer SELECT projection exactly as native federation does.
            for meta in ["_provider", "_trust", "_freshness"] {
                if rows.iter().any(|row| row.contains_key(meta))
                    && !var_names.iter().any(|v| v == meta)
                {
                    var_names.push(meta.to_string());
                }
            }
            let projected: Vec<Bindings> = rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .filter(|(k, _)| var_names.contains(k))
                        .collect()
                })
                .collect();
            Ok((projected, var_names))
        }

        GraphPattern::Distinct { inner } => {
            let (rows, vars) = eval_pattern_seeded(store, inner, ctx, seed)?;
            let mut references = std::collections::HashSet::new();
            let mut seen = Vec::new();
            let mut unique = Vec::new();
            for (i, row) in rows.into_iter().enumerate() {
                super::pattern_util::check_eval_budget(ctx, i, unique.len())?;
                // For a fixed single column, a lone reference is equal only to
                // the same dictionary id. Keep unbound rows, literals and extra
                // metadata on the full binding comparison path.
                if let [name] = vars.as_slice()
                    && row.len() == 1
                    && let Some(Value::Ref(id)) = row.get(name)
                {
                    if references.insert(*id) {
                        unique.push(row);
                    }
                } else if !seen.contains(&row) {
                    seen.push(row.clone());
                    unique.push(row);
                }
            }
            Ok((unique, vars))
        }

        GraphPattern::Slice {
            inner,
            start,
            length,
        } => {
            // Push only a prefix-safe subtree or a proven constant presence marker.
            let capped;
            let inner_ctx = match length {
                Some(len) if ordered_limit_safe(inner) => {
                    capped = TemporalContext {
                        order_limit: Some(start.saturating_add(*len)),
                        ..ctx.clone()
                    };
                    &capped
                }
                Some(len)
                    if limit_pushdown_safe(inner)
                        || super::limited_scan::eligible(inner, ctx, seed) =>
                {
                    capped = TemporalContext {
                        row_limit: Some(start.saturating_add(*len)),
                        ..ctx.clone()
                    };
                    &capped
                }
                _ => ctx,
            };
            let lazy = length.is_some() && super::limited_scan::eligible(inner, inner_ctx, seed);
            let (rows, vars) = super::limited_scan::scoped(lazy, || {
                eval_pattern_seeded(store, inner, inner_ctx, seed)
            })?;
            let sliced: Vec<Bindings> = match length {
                Some(len) => rows.into_iter().skip(*start).take(*len).collect(),
                None => rows.into_iter().skip(*start).collect(),
            };
            Ok((sliced, vars))
        }

        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => super::left_join::eval(store, left, right, expression.as_ref(), ctx, seed),

        GraphPattern::Minus { left, right } => {
            let (left_rows, left_vars) = eval_pattern_seeded(store, left, ctx, seed)?;
            let (right_rows, _) = eval_pattern_seeded(store, right, ctx, seed)?;
            let kept = super::minus::subtract(left_rows, &right_rows, ctx)?;
            Ok((kept, left_vars))
        }

        GraphPattern::Union { left, right } => {
            super::union_eval::evaluate(store, left, right, ctx, seed)
        }

        GraphPattern::OrderBy { inner, expression } => {
            let inner_ctx = TemporalContext {
                order_limit: None,
                ..ctx.clone()
            };
            let _top = super::filter_drive::TopGuard::arm(inner, expression, ctx.order_limit);
            // aegis-xacr: under a limit, hydrate OPTIONALs for only the rows
            // the limit can return.
            let pushed = ctx
                .order_limit
                .and_then(|k| super::order_pushdown::rewrite(inner, expression, k));
            let (rows, vars) = match &pushed {
                Some(rewritten) => {
                    let guard = super::order_pushdown::Guard::arm();
                    let result = eval_pattern_seeded(store, rewritten, &inner_ctx, seed)?;
                    if guard.finish() {
                        eval_pattern_seeded(store, inner, &inner_ctx, seed)?
                    } else {
                        result
                    }
                }
                None => eval_pattern_seeded(store, inner, &inner_ctx, seed)?,
            };
            super::order_pushdown::check(store, &rows, expression);
            let sorted = match ctx.order_limit {
                Some(limit) => super::order::top_rows(store, rows, expression, ctx, limit)?,
                None => super::order::sort_rows(store, rows, expression, ctx)?,
            };
            Ok((sorted, vars))
        }

        GraphPattern::Reduced { inner } => eval_pattern_seeded(store, inner, ctx, seed),

        GraphPattern::Group {
            inner,
            variables,
            aggregates,
        } => {
            if let Some(result) =
                super::count_stream::try_evaluate(store, inner, variables, aggregates, ctx, seed)?
            {
                return Ok(result);
            }
            let input = TemporalContext {
                grouped: true,
                ..ctx.clone()
            };
            let (rows, _) = eval_pattern_seeded(store, inner, &input, seed)?;
            super::group::evaluate_within(store, rows, variables, aggregates, ctx)
        }

        GraphPattern::Extend {
            inner,
            variable,
            expression,
        } => {
            let (rows, mut vars) = eval_pattern_seeded(store, inner, ctx, seed)?;
            let var_name = variable.as_str().to_string();
            let extended: Vec<Bindings> = rows
                .into_iter()
                .map(|mut row| {
                    if let Some(val) = super::filter::evaluate(store, expression, &row, ctx)? {
                        row.insert(var_name.clone(), val);
                    }
                    Ok(row)
                })
                .collect::<Result<_>>()?;
            if !vars.contains(&var_name) {
                vars.push(var_name);
            }
            Ok((extended, vars))
        }

        GraphPattern::Path {
            subject,
            path,
            object,
        } => {
            // GRAPH-variable evaluation must resolve a single candidate first.
            if matches!(ctx.graph, GraphScope::AnyNamed { .. }) {
                return Err(Error::InvalidValue(
                    "property paths under GRAPH ?g are refused: preserving one graph \
                     binding across the whole closure requires per-graph evaluation; \
                     see docs/design/named-graphs.md §6.2"
                        .to_string(),
                ));
            }
            eval_path(store, subject, path, object, ctx, seed)
        }

        // quipu #36: `GRAPH <iri> { … }` / `GRAPH ?g { … }` re-scope the enclosed
        // patterns to a named graph. Clone the context so the outer scope is
        // restored when this block returns; nested Join/Union/Filter propagate
        // the scope by threading the cloned ctx.
        GraphPattern::Graph { name, inner } => {
            if let NamedNodePattern::Variable(variable) = name {
                let graph_var = variable.as_str().to_string();
                // A seed binding the graph variable to anything but a stored term
                // (an IRI absent from the dictionary, a literal) names no graph:
                // the row has no solution. Treating it as unbound would scan every
                // graph and overwrite ?g (aegis-roth88, wu's review of quipu#429).
                if seed
                    .get(&graph_var)
                    .is_some_and(|v| !matches!(v, Value::Ref(_)))
                {
                    return Ok((Vec::new(), vec![graph_var]));
                }
                let mut candidates = graph_var::shared_candidates(store, ctx)?;
                if let Some(Value::Ref(bound)) = seed.get(&graph_var) {
                    std::sync::Arc::make_mut(&mut candidates)
                        .retain(|graph| graph.name == *bound || graph.ids.contains(bound));
                }
                let has_path = super::path_budget::contains_path(inner);
                super::path_budget::check_graphs(has_path, candidates.len())?;
                let mut pace = graph_pace::Pace::start(ctx, candidates.len());
                let mut found = vec![(Vec::new(), Vec::new()); candidates.len()];
                let mut produced = 0;
                for at in graph_pace::order(candidates.len(), pace.is_some()) {
                    let graph = &candidates[at];
                    // Every row kept below is a solution, so a pushed-down cap
                    // that is already met leaves later graphs unread.
                    if ctx.row_limit.is_some_and(|cap| produced >= cap) {
                        break;
                    }
                    let mut graph_seed = seed.clone();
                    graph_seed.insert(graph_var.clone(), Value::Ref(graph.name));
                    let mut graph_ctx = ctx.clone();
                    graph_ctx.graph = GraphScope::Named(graph.ids.clone());
                    graph_ctx.graph_loop = true;
                    graph_ctx.graph_candidates = None;
                    if has_path && graph_ctx.path_steps.is_none() {
                        graph_ctx.path_steps = Some(Default::default());
                    }
                    #[cfg(test)]
                    super::graph_filter::record_scan();
                    let (mut graph_rows, graph_vars) =
                        eval_pattern_seeded(store, inner, &graph_ctx, &graph_seed)?;
                    // GRAPH binds its name outside an inner SELECT's projection.
                    // Do not leak that name into subquery-local variables, or
                    // overwrite an incompatible explicitly projected binding.
                    graph_rows.retain_mut(|row| match row.get(&graph_var) {
                        Some(value) => value == &Value::Ref(graph.name),
                        None => {
                            row.insert(graph_var.clone(), Value::Ref(graph.name));
                            true
                        }
                    });
                    produced += graph_rows.len();
                    found[at] = (graph_rows, graph_vars);
                    // Each graph's rows are aggregate input that must be held.
                    if ctx.grouped {
                        super::pattern_util::check_eval_budget(ctx, 0, produced)?;
                    }
                    if let Some(pace) = &mut pace {
                        pace.finished_graph()?;
                    }
                }
                let (rows, mut vars) = graph_pace::in_registry_order(found);
                if !vars.contains(&graph_var) {
                    vars.push(graph_var);
                }
                return Ok((rows, vars));
            }
            let mut scoped = ctx.clone();
            scoped.graph = match name {
                // Unknown graph IRI -> an id that matches nothing, never a
                // silent fall-through. A FROM NAMED restriction that excludes
                // this graph likewise makes it invisible (id -1).
                NamedNodePattern::NamedNode(iri) => {
                    let mut gids = store.lookup_all(iri.as_str())?;
                    if let Some(visible) = &ctx.named_dataset {
                        gids.retain(|gid| visible.contains(gid));
                    }
                    if gids.is_empty() {
                        gids.push(-1);
                    }
                    GraphScope::Named(gids)
                }
                // GRAPH ?g ranges the active named graphs — all of them, or the
                // FROM NAMED restriction when the query set one.
                NamedNodePattern::Variable(v) => GraphScope::AnyNamed {
                    var: v.as_str().to_string(),
                    restrict: ctx.named_dataset.clone(),
                },
            };
            let (rows, mut vars) = eval_pattern_seeded(store, inner, &scoped, seed)?;
            if let NamedNodePattern::Variable(v) = name {
                let g_var = v.as_str().to_string();
                if !vars.contains(&g_var) {
                    vars.push(g_var);
                }
            }
            Ok((rows, vars))
        }

        #[cfg(feature = "remote")]
        GraphPattern::Service {
            name,
            inner,
            silent,
        } => {
            if crate::rdf_terms_v2::reject("unsupported-kind") {
                return Err(crate::rdf_terms_v2::refusal("unsupported-kind"));
            }
            let endpoint = match name {
                NamedNodePattern::NamedNode(iri) => iri.as_str(),
                NamedNodePattern::Variable(_) => {
                    return Err(Error::InvalidValue(
                        "variable SERVICE endpoints are refused; use a configured endpoint IRI"
                            .into(),
                    ));
                }
            };
            let Some(remotes) = &ctx.service_remotes else {
                return if *silent {
                    Ok((vec![seed.clone()], seed.keys().cloned().collect()))
                } else {
                    Err(Error::InvalidValue(format!(
                        "SERVICE endpoint '{endpoint}' is unavailable: no configured remotes"
                    )))
                };
            };
            let remote_query = format!("SELECT * WHERE {{ {inner} }}");
            let outcome = crate::provider::query_configured_service_with_deadline(
                store,
                remotes,
                endpoint,
                &remote_query,
                ctx.deadline,
            );
            let (result, provider, label) = match outcome {
                Ok(v) => v,
                // SILENT tolerates an unreachable endpoint, not a policy
                // refusal: a label-floor denial must not become an answer
                // that quietly omits the refused remote.
                Err(e) if *silent && !matches!(e, Error::PolicyDenied(_)) => {
                    return Ok((vec![seed.clone()], seed.keys().cloned().collect()));
                }
                Err(e) => return Err(e),
            };
            let crate::sparql::QueryResult::Select {
                mut variables,
                rows,
            } = result
            else {
                return Err(Error::InvalidValue(
                    "SERVICE endpoint returned a non-SELECT result".into(),
                ));
            };
            for meta in ["_provider", "_trust", "_freshness"] {
                if !variables.iter().any(|v| v == meta)
                    && (meta == "_provider"
                        || (meta == "_trust" && label.trust.is_some())
                        || (meta == "_freshness" && label.freshness.is_some()))
                {
                    variables.push(meta.to_string());
                }
            }
            let mut bounded = Vec::new();
            for (i, row) in rows.into_iter().enumerate() {
                super::pattern_util::check_eval_budget(ctx, i, bounded.len())?;
                // Provider labels describe the response; they are not remote
                // query variables and must not constrain a later SERVICE join.
                // Merge the RDF bindings first, then stamp this response's label.
                if let Some(mut merged) = merge_bindings(seed, &row) {
                    merged.insert("_provider".into(), Value::Str(provider.clone()));
                    if let Some(trust) = &label.trust {
                        merged.insert("_trust".into(), Value::Str(trust.to_string()));
                    }
                    if let Some(freshness) = &label.freshness {
                        merged.insert("_freshness".into(), Value::Str(freshness.to_string()));
                    }
                    bounded.push(merged);
                }
            }
            Ok((bounded, variables))
        }

        // `rudof_lib` enables spargebra's SPARQL 1.2 variants under `full`,
        // while the smaller builds have an exhaustive SPARQL 1.1 enum.
        #[allow(unreachable_patterns)]
        _ => Err(Error::InvalidValue(format!(
            "unsupported graph pattern: {pattern}"
        ))),
    }
}

/// Evaluate a property path pattern (SPARQL 1.1 property paths).
fn eval_path(
    store: &Store,
    subject: &TermPattern,
    path: &PropertyPathExpression,
    object: &TermPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<(Vec<Bindings>, Vec<String>)> {
    use super::property_path::{eval_path_pattern, path_pattern_vars};

    let all_rows = super::path_budget::with_scan_budget(ctx, || {
        eval_path_pattern(store, subject, path, object, seed, ctx)
    })?;
    let vars = path_pattern_vars(subject, object);
    Ok((all_rows, vars))
}

// Re-export from pattern_util for callers that import from pattern.
pub use super::pattern_util::{
    bind_var, join_rows, merge_bindings, resolve_object_pattern, resolve_predicate_pattern,
    resolve_subject_pattern, triple_pattern_vars,
};
// Re-export the store-facing leaf so `pattern::eval_bgp` keeps resolving.
pub use super::triple::{eval_bgp, eval_triple_pattern};
