//! Pattern evaluation utilities — variable binding, resolution, and join logic.

use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};

use crate::error::Result;
use crate::store::Store;
use crate::types::Value;

use super::TemporalContext;

pub use super::Bindings;

/// Try to bind a variable. Returns false if incompatible with existing binding.
pub fn bind_var(bindings: &mut Bindings, var: &str, value: Value, compatible: &mut bool) -> bool {
    if let Some(existing) = bindings.get(var) {
        if existing != &value {
            *compatible = false;
            return false;
        }
    } else {
        bindings.insert(var.to_string(), value);
    }
    true
}

/// Resolve a subject pattern to an IRI string if it's bound.
///
/// A variable (or a parser-generated blank node, which acts as one in path
/// sequences) that an earlier pattern already bound to a node is resolved to
/// that node's IRI, exactly as if the query had named it. Before this, a bound
/// node returned `None` (the first engine's "We'd need store to resolve, skip
/// for now"), so every pattern after the first in a nested-loop join scanned
/// EVERY fact with its predicate and filtered in Rust: one bound subject cost
/// ~0.85 s on a 2.6M-fact store where the named-IRI form costs ~9 ms
/// (aegis-o3l46b). Going through the IRI, not the raw id, keeps attached
/// layers correct: the caller's `lookup_all` maps it to every layer's id.
///
/// `None` means "unbound" only for a pattern that passed [`binds_no_node`]: a
/// variable bound to a literal, an IRI no dictionary knows or the `-1`
/// sentinel also resolves to `None`, and a caller that scans on it reads every
/// fact in scope for a binding that can match none.
///
/// # Errors
/// [`crate::Error::Sqlite`] if resolving the bound id fails.
pub fn resolve_subject_pattern(
    store: &Store,
    pattern: &TermPattern,
    bindings: &Bindings,
) -> Result<Option<String>> {
    let bound = |name: &str| -> Result<Option<String>> {
        match bindings.get(name) {
            Some(Value::Ref(id)) if *id >= 0 => store.resolve(*id).map(Some),
            _ => Ok(None),
        }
    };
    match pattern {
        TermPattern::NamedNode(n) => Ok(Some(n.as_str().to_string())),
        TermPattern::BlankNode(b) => bound(b.as_str()),
        TermPattern::Variable(v) => bound(v.as_str()),
        TermPattern::Literal(_) => Ok(None),
        #[cfg(feature = "shacl")]
        TermPattern::Triple(_) => Ok(None),
    }
}

/// Resolve a predicate pattern to an IRI string if it's bound.
///
/// A predicate variable bound by an earlier pattern is resolved to its IRI,
/// for the same reason and with the same sentinel rule as
/// [`resolve_subject_pattern`].
///
/// # Errors
/// [`crate::Error::Sqlite`] if resolving the bound id fails.
pub fn resolve_predicate_pattern(
    store: &Store,
    pattern: &NamedNodePattern,
    bindings: &Bindings,
) -> Result<Option<String>> {
    match pattern {
        NamedNodePattern::NamedNode(n) => Ok(Some(n.as_str().to_string())),
        NamedNodePattern::Variable(v) => match bindings.get(v.as_str()) {
            Some(Value::Ref(id)) if *id >= 0 => store.resolve(*id).map(Some),
            _ => Ok(None),
        },
    }
}

/// Resolve an object pattern to a Value if it's a concrete term.
pub fn resolve_object_pattern(
    store: &Store,
    pattern: &TermPattern,
    bindings: &Bindings,
) -> Result<Option<Value>> {
    match pattern {
        TermPattern::NamedNode(n) => {
            // A fixed object may exist only in a routed owner's dictionary.
            // Keep lookup() local-only. This ID is a representative, not an
            // object scan restriction: triple's SQL leaf resolves it back to
            // the IRI and expands lookup_all into sql_ref_in when attachments
            // exist. Other Ref consumers must likewise expand or decline an
            // aliased ID (as the status pushdowns do).
            if let Some(id) = store.lookup_all(n.as_str())?.first().copied() {
                Ok(Some(Value::Ref(id)))
            } else {
                Ok(Some(Value::Ref(-1))) // Will never match
            }
        }
        TermPattern::Literal(lit) => Ok(Some(super::filter::literal_to_value(lit))),
        TermPattern::Variable(v) => {
            // If already bound, use that value.
            Ok(bindings.get(v.as_str()).cloned())
        }
        TermPattern::BlankNode(b) => {
            // Blank nodes act as join variables — check existing bindings.
            Ok(bindings.get(b.as_str()).cloned())
        }
        #[cfg(feature = "shacl")]
        TermPattern::Triple(_) => Ok(None),
    }
}

/// Whether `tp`'s subject or predicate is bound to something no fact can have
/// there, so the pattern has no solution under `bindings`.
///
/// A fact's subject and predicate are always stored terms, and a stored term
/// binds as a non-negative [`Value::Ref`]. A `VALUES` IRI that no dictionary
/// knows keeps its text ([`super::values`]) or gets a query-only negative id,
/// and an object binding may be a literal. None of them equals any fact's
/// subject, yet [`resolve_subject_pattern`] reports them as `None`, exactly as
/// it reports an unbound variable. The leaf then read the whole graph and
/// rejected every row: one unknown IRI in `VALUES ?s { … }` cost 16.9M SQLite
/// VM steps on a 1M-fact store, where the known subjects cost 870.
pub(super) fn binds_no_node(tp: &TriplePattern, bindings: &Bindings) -> bool {
    let no_node = |name: &str| {
        bindings
            .get(name)
            .is_some_and(|value| !matches!(value, Value::Ref(id) if *id >= 0))
    };
    (match &tp.subject {
        TermPattern::Variable(v) => no_node(v.as_str()),
        TermPattern::BlankNode(b) => no_node(b.as_str()),
        _ => false,
    }) || matches!(&tp.predicate, NamedNodePattern::Variable(v) if no_node(v.as_str()))
}

/// The answer of a BGP in which some pattern [`binds_no_node`] under `seed`:
/// no rows, and the header every other plan reports.
pub(super) fn unmatchable_bgp(
    patterns: &[TriplePattern],
    seed: &Bindings,
) -> Option<(Vec<Bindings>, Vec<String>)> {
    if !patterns.iter().any(|tp| binds_no_node(tp, seed)) {
        return None;
    }
    let mut vars = Vec::new();
    for var in patterns.iter().flat_map(triple_pattern_vars) {
        if !vars.contains(&var) {
            vars.push(var);
        }
    }
    Some((Vec::new(), vars))
}

/// Get all variable names from a triple pattern.
/// Includes `BlankNode` names since spargebra uses them as join variables for
/// property path sequences (p/q is expanded into BGP with intermediate blank nodes).
pub fn triple_pattern_vars(tp: &TriplePattern) -> Vec<String> {
    let mut vars = Vec::new();
    match &tp.subject {
        TermPattern::Variable(v) => vars.push(v.as_str().to_string()),
        TermPattern::BlankNode(b) => vars.push(b.as_str().to_string()),
        _ => {}
    }
    if let NamedNodePattern::Variable(v) = &tp.predicate {
        vars.push(v.as_str().to_string());
    }
    match &tp.object {
        TermPattern::Variable(v) => vars.push(v.as_str().to_string()),
        TermPattern::BlankNode(b) => vars.push(b.as_str().to_string()),
        _ => {}
    }
    vars
}

/// How many pure-Rust loop iterations between deadline polls. Row-cap checks
/// are a usize compare and run every iteration; the deadline poll (`Deadline::passed`) is the only
/// cost worth amortizing.
pub const BUDGET_POLL_STRIDE: usize = 1024;

/// Enforce the evaluation budget from inside a pure-Rust loop.
///
/// The mfg0 wedge: `merge_bindings` cloned exploded binding tables at 100%
/// CPU for ~4 hours while holding the store mutex — the `SQLite` progress
/// handler never fired (no `SQLite` in the loop) and the between-operator
/// check never ran (control never left the join). Any loop that can grow
/// with the product of its inputs must call this.
///
/// `produced` is checked against the row cap on every call; the deadline is
/// polled only when `i` is a multiple of [`BUDGET_POLL_STRIDE`]. The zero
/// timeout fields are placeholders `query_temporal` rewrites with real
/// elapsed/limit values.
#[inline]
pub fn check_eval_budget(
    ctx: &TemporalContext,
    i: usize,
    produced: usize,
) -> crate::error::Result<()> {
    if let Some(cap) = ctx.row_cap
        && produced > cap
    {
        return Err(crate::error::Error::QueryComplexity { limit: cap });
    }
    if i.is_multiple_of(BUDGET_POLL_STRIDE) {
        super::cancellation::check()?;
    }
    if i.is_multiple_of(BUDGET_POLL_STRIDE) && ctx.deadline.is_some_and(|dl| dl.passed()) {
        return Err(crate::error::Error::QueryTimeout {
            elapsed_ms: 0,
            limit_ms: 0,
        });
    }
    Ok(())
}

/// Join two sets of bindings on shared variables, under the evaluation
/// budget: the nested loop is exactly where a join explodes, so the budget is
/// enforced here and not merely around the call.
pub fn join_rows(
    left: &[Bindings],
    right: &[Bindings],
    ctx: &TemporalContext,
) -> crate::error::Result<Vec<Bindings>> {
    // A UNION can leave the join variable unbound on some rows. Unlike
    // a BGP hash join, those rows must still match every left operand.
    if left.len() >= 64
        && right.len() >= 64
        && let Some(key) = super::join_key::JoinKey::choose(left, right, ctx)?
    {
        return probe_references(left, right, &key, ctx);
    }
    let mut results = Vec::new();
    let mut i = 0usize;
    for l in left {
        for r in right {
            check_eval_budget(ctx, i, results.len())?;
            i += 1;
            if let Some(merged) = merge_bindings(l, r) {
                results.push(merged);
            }
        }
    }
    super::profile::choice("join_nested_pairs", i, Some(results.len()));
    Ok(results)
}

// Keep right ordinals so interspersed wildcard rows retain their original
// positions. merge_bindings remains the authority for every other column.
fn probe_references(
    left: &[Bindings],
    right: &[Bindings],
    key: &super::join_key::JoinKey<'_>,
    ctx: &TemporalContext,
) -> Result<Vec<Bindings>> {
    let mut buckets = std::collections::HashMap::<u64, Vec<usize>>::new();
    let mut unbound = Vec::new();
    for (pos, row) in right.iter().enumerate() {
        check_eval_budget(ctx, pos, 0)?;
        match key.bucket(row) {
            Some(bucket) => buckets.entry(bucket).or_default().push(pos),
            None => unbound.push(pos),
        }
    }
    let mut out = Vec::new();
    let mut probes = 0;
    for (i, l) in left.iter().enumerate() {
        check_eval_budget(ctx, i, out.len())?;
        let mut emit = |pos: usize| -> Result<()> {
            check_eval_budget(ctx, probes, out.len())?;
            probes += 1;
            if let Some(row) = merge_bindings(l, &right[pos]) {
                out.push(row);
            }
            Ok(())
        };
        if let Some(bucket) = key.bucket(l) {
            let mut other = unbound.iter().copied().peekable();
            if let Some(matches) = buckets.get(&bucket) {
                for &pos in matches {
                    while let Some(j) = other.next_if(|j| *j < pos) {
                        emit(j)?;
                    }
                    emit(pos)?;
                }
            }
            for j in other {
                emit(j)?;
            }
        } else {
            for j in 0..right.len() {
                emit(j)?;
            }
        }
    }
    check_eval_budget(ctx, probes, out.len())?;
    super::profile::choice("join_keyed_pairs", probes, Some(out.len()));
    Ok(out)
}

/// Merge two binding rows. Returns None if they conflict on shared variables.
pub fn merge_bindings(a: &Bindings, b: &Bindings) -> Option<Bindings> {
    let mut merged = a.clone();
    for (k, v) in b {
        // Federation labels are response metadata, not SPARQL variables. Two
        // SERVICE operands may legitimately name different providers; their
        // labels must never turn otherwise-compatible RDF bindings into a
        // failed join. The later operand's metadata describes the merged row.
        if matches!(k.as_str(), "_provider" | "_trust" | "_freshness") {
            merged.insert(k.clone(), v.clone());
            continue;
        }
        if let Some(existing) = merged.get(k) {
            if existing != v {
                return None;
            }
        } else {
            merged.insert(k.clone(), v.clone());
        }
    }
    Some(merged)
}

/// Test graph patterns nested anywhere in a scalar expression.
pub(super) fn any_exists(
    expr: &spargebra::algebra::Expression,
    test: fn(&spargebra::algebra::GraphPattern) -> bool,
) -> bool {
    use spargebra::algebra::Expression;
    any_expression(
        expr,
        &|e| matches!(e, Expression::Exists(inner) if test(inner)),
    )
}

/// Test `expr` and every scalar expression inside it, but not the patterns of
/// an `EXISTS`.
pub(super) fn any_expression(
    expr: &spargebra::algebra::Expression,
    test: &dyn Fn(&spargebra::algebra::Expression) -> bool,
) -> bool {
    use spargebra::algebra::Expression;
    if test(expr) {
        return true;
    }
    let visit = |child: &Expression| any_expression(child, test);
    use Expression::*;
    match expr {
        Or(a, b)
        | And(a, b)
        | Equal(a, b)
        | SameTerm(a, b)
        | Greater(a, b)
        | GreaterOrEqual(a, b)
        | Less(a, b)
        | LessOrEqual(a, b)
        | Add(a, b)
        | Subtract(a, b)
        | Multiply(a, b)
        | Divide(a, b) => visit(a) || visit(b),
        In(a, args) => visit(a) || args.iter().any(visit),
        UnaryPlus(inner) | UnaryMinus(inner) | Not(inner) => visit(inner),
        If(a, b, c) => visit(a) || visit(b) || visit(c),
        Coalesce(args) | FunctionCall(_, args) => args.iter().any(visit),
        Exists(_) | NamedNode(_) | Literal(_) | Variable(_) | Bound(_) => false,
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    #[test]
    fn reference_probe_preserves_union_wildcards_duplicates_and_order() {
        let rows = |name: &str| {
            (0..90)
                .map(|i| {
                    let mut row = Bindings::default();
                    row.insert(name.into(), Value::Int(i));
                    match i % 10 {
                        1 => {}
                        2 => {
                            row.insert("x".into(), Value::Str("literal".into()));
                        }
                        _ => {
                            row.insert("x".into(), Value::Ref(i % 5));
                        }
                    }
                    row
                })
                .collect::<Vec<_>>()
        };
        let left = rows("a");
        let right = rows("b");
        let expected: Vec<_> = left
            .iter()
            .flat_map(|l| right.iter().filter_map(move |r| merge_bindings(l, r)))
            .collect();
        assert_eq!(
            join_rows(&left, &right, &TemporalContext::default()).unwrap(),
            expected
        );
        let capped = TemporalContext {
            row_cap: Some(10),
            ..Default::default()
        };
        assert!(join_rows(&left, &right, &capped).is_err());
    }
}
