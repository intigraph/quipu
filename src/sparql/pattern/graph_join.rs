//! Semijoin two current, constant GRAPH scans on a required subject.
use super::{
    Bindings, GraphPattern, GraphScope, NamedNodePattern, Result, Store, TemporalContext,
    TermPattern, Value, eval_pattern_seeded, join_rows,
};
use crate::read_authorization::phases::enter;
use crate::sparql::pattern_util::{check_eval_budget, triple_pattern_vars};
use spargebra::term::TriplePattern;
use std::collections::BTreeSet;

// Bound speculation independently of the response limit. Leave bind slots
// for graph IDs and stay below SQLite's bundled variable limit.
const MAX_ROWS: usize = 131_072;
const MAX_IDS: usize = 16_384;

pub(super) fn leaf(pattern: &GraphPattern) -> Option<(&str, &TriplePattern, &str)> {
    let GraphPattern::Graph {
        name: NamedNodePattern::NamedNode(name),
        inner,
    } = pattern
    else {
        return None;
    };
    let GraphPattern::Bgp { patterns } = inner.as_ref() else {
        return None;
    };
    let [tp] = patterns.as_slice() else {
        return None;
    };
    let (TermPattern::Variable(s), NamedNodePattern::Variable(p), TermPattern::Variable(o)) =
        (&tp.subject, &tp.predicate, &tp.object)
    else {
        return None;
    };
    // Federation metadata is overwritten rather than equality-joined.
    if s == p || s == o || p == o || matches!(s.as_str(), "_provider" | "_trust" | "_freshness") {
        return None;
    }
    Some((name.as_str(), tp, s.as_str()))
}

pub(super) fn try_eval(
    store: &Store,
    left: &GraphPattern,
    right: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Result<Option<(Vec<Bindings>, Vec<String>)>> {
    if !store.alias_view
        || !seed.is_empty()
        || ctx.valid_at.is_some()
        || ctx.as_of_tx.is_some()
        || ctx.entails_rdfs
        || ctx.string_narrows.is_some()
        || ctx.row_limit.is_some()
        || ctx.materialization_cap.is_some()
    {
        return Ok(None);
    }
    let (Some((graph, tp, key)), Some((other, _, right_key))) = (leaf(left), leaf(right)) else {
        return Ok(None);
    };
    if key != right_key || graph == other {
        return Ok(None);
    }

    // One extra binding distinguishes an exact fit from an incomplete set.
    // Never use a result prefix as the right operand.
    let (max_rows, max_ids) = (MAX_ROWS, MAX_IDS);
    #[cfg(test)]
    let (max_rows, max_ids) = crate::sparql::probes::BOUNDS
        .get()
        .unwrap_or((max_rows, max_ids));
    let probe = TemporalContext {
        row_limit: Some(max_rows + 1),
        ..ctx.clone()
    };
    struct RestorePhase;
    impl Drop for RestorePhase {
        fn drop(&mut self) {
            enter("sparql");
        }
    }
    let _restore = RestorePhase;
    enter("sparql_right_scan");
    let (right_rows, right_vars) = crate::sparql::limited_scan::with_grouped_right(|| {
        eval_pattern_seeded(store, right, &probe, seed)
    })?;
    if right_rows.len() > max_rows {
        return Ok(None);
    }
    enter("sparql_subjects");
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for (i, row) in right_rows.iter().enumerate() {
        check_eval_budget(ctx, i, 0)?;
        let Some(Value::Ref(id)) = row.get(key) else {
            return Ok(None);
        };
        if seen.insert(*id) {
            // Physical IDs can differ across members for the same IRI.
            ids.extend(store.lookup_all(&store.resolve(*id)?)?);
            if ids.len() > max_ids {
                return Ok(None);
            }
        }
    }

    let mut gids = store.lookup_all(graph)?;
    if let Some(visible) = &ctx.named_dataset {
        gids.retain(|id| visible.contains(id));
    }
    let scoped = TemporalContext {
        graph: GraphScope::Named(gids),
        ..ctx.clone()
    };
    let ids: Vec<_> = ids.into_iter().collect();
    enter("sparql_left_scan");
    let left_rows = crate::sparql::triple::joined_subjects(store, tp, &scoped, &ids)?;
    // Retain right multiplicity, left-major order and all other equalities.
    enter("sparql_join");
    let joined = join_rows(&left_rows, &right_rows, ctx)?;
    let mut vars = triple_pattern_vars(tp);
    for var in right_vars {
        if !vars.contains(&var) {
            vars.push(var);
        }
    }
    crate::sparql::profile::choice("graph_subject_join", right_rows.len(), Some(joined.len()));
    Ok(Some((joined, vars)))
}
