//! Choose the pattern order of a nested-loop group that has an `rdf:type`
//! pattern.
//!
//! Such a group skips the read-model hash join, because a constant type is
//! evaluated over its subclasses. It used to run in written order, one
//! evaluation per accumulated row, so `?repo name "x" . ?a a Activity .
//! ?a inRepo ?repo` read every activity in the graph and probed each one.
//! Only the order is chosen here; the evaluation of each pattern is unchanged.
//!
//! The order comes from [`join_plan`] over cheap cardinalities: an exact count
//! while it stays within [`ROUNDS`], otherwise a fixed rank. A type or a whole
//! predicate says nothing about how many rows join to it, so its count competes
//! with a fixed subject or object only when both describe the same subject.

use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};

use super::join::join_plan;
use super::pattern_util::{
    check_eval_budget, resolve_object_pattern, resolve_predicate_pattern, resolve_subject_pattern,
    triple_pattern_vars,
};
use super::rdfs::{collect_class_and_subclasses, expands_subclasses, is_rdf_type_pattern};
use super::sql_in::{sql_graph_in, sql_id_in};
use super::{Bindings, GraphScope, TemporalContext};
use crate::error::Result;
use crate::store::Store;
use crate::types::Value;

/// Fact rows one count may examine. The second round runs only when nothing
/// was small enough for the first, so a selective group pays for the first.
const ROUNDS: [usize; 2] = [64, 4096];
/// Ranks of patterns without an exact count. They sort after every count.
const FIXED_TERM: usize = ROUNDS[1] + 1;
const TYPE: usize = FIXED_TERM + 1;
const PREDICATE: usize = TYPE + 1;
const UNBOUND: usize = PREDICATE + 1;

/// The order in which to evaluate `patterns`, as source indexes.
pub(super) fn plan(
    store: &Store,
    patterns: &[TriplePattern],
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Vec<usize>> {
    let source = || (0..patterns.len()).collect::<Vec<_>>();
    if patterns.len() < 2
        || !patterns.iter().any(is_rdf_type_pattern)
        // Every pattern is already a point probe.
        || super::bound_subject_bgp::all_subjects_fixed(patterns, seed)
    {
        return Ok(source());
    }
    // The seed's variables are constants here. Joining on one connects nothing.
    let vars: Vec<Vec<String>> = patterns
        .iter()
        .map(|tp| {
            let mut vars = triple_pattern_vars(tp);
            vars.retain(|v| !seed.contains_key(v));
            vars
        })
        .collect();
    // A pushed-down string FILTER narrows its variable by an amount no count
    // shows, and its text index serves only the first pattern. Leave it there.
    if ctx.string_narrows.as_ref().is_some_and(|narrows| {
        narrows
            .iter()
            .any(|n| vars.iter().flatten().any(|v| *v == n.var))
    }) {
        return Ok(source());
    }
    // A pattern with no free variable is a test: it can only remove rows.
    let (mut order, open): (Vec<usize>, Vec<usize>) =
        source().into_iter().partition(|&i| vars[i].is_empty());
    let cardinalities = cardinalities(store, patterns, &open, ctx, seed)?;
    let open_vars: Vec<Vec<String>> = open.iter().map(|&i| vars[i].clone()).collect();
    let planned = join_plan(
        &open_vars,
        &cardinalities,
        &std::collections::HashSet::new(),
    );
    order.extend(planned.into_iter().map(|k| open[k]));
    Ok(order)
}

/// Whether `existing` binds the subject of `tp` to a literal. No triple has
/// one, but the scan cannot seek on it and would read the whole relation.
pub(super) fn literal_subject(tp: &TriplePattern, existing: &Bindings) -> bool {
    matches!(&tp.subject, TermPattern::Variable(v)
        if existing.get(v.as_str()).is_some_and(|value| !matches!(value, Value::Ref(_))))
}

fn cardinalities(
    store: &Store,
    patterns: &[TriplePattern],
    open: &[usize],
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Vec<usize>> {
    let fixed = |tp: &TriplePattern| {
        !is_rdf_type_pattern(tp) && (is_fixed(&tp.subject, seed) || is_fixed(&tp.object, seed))
    };
    let mut out: Vec<usize> = open
        .iter()
        .map(|&i| match &patterns[i] {
            tp if fixed(tp) => FIXED_TERM,
            tp if is_rdf_type_pattern(tp) => TYPE,
            tp if matches!(tp.predicate, NamedNodePattern::NamedNode(_)) => PREDICATE,
            _ => UNBOUND,
        })
        .collect();
    // An attached layer contributes some of its graphs through a view, where a
    // LIMIT does not bound the rows examined. Use the ranks alone.
    if store.has_attachments() {
        return Ok(out);
    }
    let (anchors, others): (Vec<usize>, Vec<usize>) =
        (0..open.len()).partition(|&k| fixed(&patterns[open[k]]));
    let others: Vec<usize> = others
        .into_iter()
        .filter(|&k| {
            anchors
                .iter()
                .all(|&a| patterns[open[a]].subject == patterns[open[k]].subject)
        })
        .collect();
    for limit in ROUNDS {
        for group in [&anchors, &others] {
            let mut counted = false;
            for &k in group {
                check_eval_budget(ctx, 0, 0)?;
                if let Some(rows) = count(store, &patterns[open[k]], ctx, seed, limit)? {
                    out[k] = rows;
                    counted = true;
                }
            }
            if counted {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// A constant term, or a variable the seed binds.
fn is_fixed(term: &TermPattern, seed: &Bindings) -> bool {
    // An if-chain, not a match: TermPattern's variant set depends on features.
    if let TermPattern::Variable(v) = term {
        seed.contains_key(v.as_str())
    } else if let TermPattern::BlankNode(b) = term {
        seed.contains_key(b.as_str())
    } else {
        matches!(term, TermPattern::NamedNode(_) | TermPattern::Literal(_))
    }
}

/// An upper bound on the pattern's solutions, or `None` once more than `limit`
/// fact rows were examined.
///
/// The inner conditions are always an index prefix, so `LIMIT` there bounds
/// the rows read and not only the rows that match. The remaining conditions
/// apply outside it. Zero is exact.
fn count(
    store: &Store,
    tp: &TriplePattern,
    ctx: &TemporalContext,
    seed: &Bindings,
    limit: usize,
) -> Result<Option<usize>> {
    const CURRENT: &str = "op = 1 AND valid_to IS NULL";
    let id_of = |iri: Option<String>| iri.map(|iri| store.lookup(&iri)).transpose();
    let subject = id_of(resolve_subject_pattern(store, &tp.subject, seed)?)?;
    let predicate = id_of(resolve_predicate_pattern(store, &tp.predicate, seed)?)?;
    // A term that is not in the dictionary matches nothing.
    if subject == Some(None) || predicate == Some(None) {
        return Ok(Some(0));
    }
    let (subject, predicate) = (subject.flatten(), predicate.flatten());
    let expands = is_rdf_type_pattern(tp) && expands_subclasses(ctx);
    let mut values: Vec<Vec<u8>> = match &tp.object {
        TermPattern::NamedNode(class) if expands => {
            collect_class_and_subclasses(store, class.as_str())?
                .into_iter()
                .map(|id| Value::Ref(id).to_bytes())
                .collect()
        }
        object => resolve_object_pattern(store, object, seed)?
            .map_or_else(Vec::new, |value| value.physical_aliases()),
    };
    if expands && values.is_empty() {
        return Ok(Some(0));
    }
    values.sort_unstable();
    values.dedup();

    let current = ctx.valid_at.is_none() && ctx.as_of_tx.is_none();
    let graph = if expands {
        Some(0)
    } else {
        ctx.graph.single_graph()
    };
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let in_graph = match (graph, &ctx.graph) {
        (Some(g), _) => sql_graph_in(&[g], &mut params),
        (None, GraphScope::Default(ids) | GraphScope::Named(ids)) => sql_graph_in(ids, &mut params),
        (None, GraphScope::AnyNamed { restrict, .. }) => match restrict {
            Some(ids) => sql_graph_in(ids, &mut params),
            None => "g <> 0".to_string(),
        },
    };
    let has_predicate = predicate.map(|a| sql_id_in("a", &[a], &mut params));
    let visible = if current { CURRENT } else { "op = 1" }.to_string();

    let mut inner: Vec<String> = Vec::new();
    let mut outer: Vec<String> = Vec::new();
    if let Some(e) = subject {
        // idx_geav (g, e, a), or the (e, a) key without a single graph.
        inner.push(sql_id_in("e", &[e], &mut params));
        inner.extend(has_predicate);
        if graph.is_some() {
            &mut inner
        } else {
            &mut outer
        }
        .push(in_graph);
        outer.push(visible);
        values.clear();
    } else if !values.is_empty() {
        if current && graph.is_some() {
            // idx_active_vge (v, g).
            inner.extend([in_graph, visible]);
            outer.extend(has_predicate);
        } else {
            // idx_vaet (v, a).
            inner.extend(has_predicate);
            outer.extend([in_graph, visible]);
        }
    } else if let Some(has_predicate) = has_predicate {
        inner.push(has_predicate);
        if current && graph.is_some_and(|g| g > 0) {
            // idx_current_gaev (g, a); its partial condition is spelled out.
            inner.extend([in_graph, "g > 0".to_string(), visible]);
        } else {
            // idx_current_aev (a), or idx_aevt for a historical read.
            if current { &mut inner } else { &mut outer }.push(visible);
            outer.push(in_graph);
        }
    } else {
        return Ok(None);
    }
    let by_value = !values.is_empty();
    if by_value {
        // One value at a time: an IN list can lead SQLite to an index on `g`.
        inner.push(format!("v = ?{}", params.len() + 2));
    }
    if outer.is_empty() {
        outer.push("1".to_string());
    }
    let sql = format!(
        "SELECT COUNT(*), COALESCE(SUM({}), 0) FROM \
         (SELECT a, g, op, valid_to FROM facts WHERE {} LIMIT ?{})",
        outer.join(" AND "),
        inner.join(" AND "),
        params.len() + 1,
    );
    let mut stmt = store.prepare_cached(&sql)?;
    let (mut examined, mut matching) = (0usize, 0usize);
    let probes: Vec<Option<&Vec<u8>>> = if by_value {
        values.iter().map(Some).collect()
    } else {
        vec![None]
    };
    for value in probes {
        let left = i64::try_from(limit + 1 - examined).unwrap_or(i64::MAX);
        let mut bound: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(std::convert::AsRef::as_ref).collect();
        bound.push(&left);
        if let Some(value) = value {
            bound.push(value);
        }
        let (rows, hits): (i64, i64) =
            stmt.query_row(bound.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))?;
        examined += usize::try_from(rows).unwrap_or(usize::MAX);
        matching += usize::try_from(hits).unwrap_or(usize::MAX);
        if examined > limit {
            return Ok(None);
        }
    }
    Ok(Some(matching))
}

#[cfg(test)]
#[path = "nested_order_tests.rs"]
mod tests;
