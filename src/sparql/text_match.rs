//! Lower virtual text predicates before stored-fact optimizer shortcuts.
use spargebra::algebra::GraphPattern as GP;
use spargebra::term::{
    GroundTerm, Literal, NamedNode, NamedNodePattern, TermPattern, TriplePattern,
};

use super::{GraphScope, TemporalContext};
use crate::{Error, Result, Store};

const MATCH: &str = "urn:quipu:textMatch";
const SCORE: &str = "urn:quipu:textScore";

fn predicate(tp: &TriplePattern, iri: &str) -> bool {
    matches!(&tp.predicate, NamedNodePattern::NamedNode(n) if n.as_str() == iri)
}

// Dependency feature unification can add LATERAL to this algebra.
#[allow(clippy::match_wildcard_for_single_variants)]
pub(super) fn contains(p: &GP) -> bool {
    match p {
        GP::Bgp { patterns } => patterns
            .iter()
            .any(|p| predicate(p, MATCH) || predicate(p, SCORE)),
        GP::Path { path, .. } => super::text_validate::path_reserved(path),
        GP::Service { inner, .. } => contains(inner),
        GP::Join { left, right }
        | GP::Union { left, right }
        | GP::Minus { left, right }
        | GP::LeftJoin { left, right, .. } => contains(left) || contains(right),
        GP::Graph { inner, .. }
        | GP::Filter { inner, .. }
        | GP::Extend { inner, .. }
        | GP::OrderBy { inner, .. }
        | GP::Project { inner, .. }
        | GP::Distinct { inner }
        | GP::Reduced { inner }
        | GP::Slice { inner, .. }
        | GP::Group { inner, .. } => contains(inner),
        _ => false,
    }
}

pub(super) fn invalid(message: &str) -> Error {
    Error::InvalidValue(format!("textMatch: {message}"))
}

fn join(left: GP, right: GP) -> GP {
    GP::Join {
        left: Box::new(left),
        right: Box::new(right),
    }
}

/// Called only when the subtree contains a virtual predicate. Graph wrappers
/// are retained, and each search receives exactly their active dataset.
pub(super) fn lower(store: &Store, p: &GP, ctx: &TemporalContext) -> Result<GP> {
    let mut remaining = ctx.materialization_cap.or(ctx.row_cap).unwrap_or(100_000);
    lower_bounded(store, p, ctx, &mut remaining)
}

fn lower_bounded(
    store: &Store,
    p: &GP,
    ctx: &TemporalContext,
    remaining: &mut usize,
) -> Result<GP> {
    super::pattern_util::check_eval_budget(ctx, 0, 0)?;
    if !contains(p) {
        return Ok(p.clone());
    }
    if ctx.as_of_tx.is_some() || store.has_attachments() {
        return Err(invalid(
            "transaction snapshots and attached stores are unsupported",
        ));
    }
    if let GP::Bgp { patterns } = p {
        return bgp(store, patterns, ctx, remaining);
    }
    if let GP::Graph { name, inner } = p {
        return graph(store, name, inner, ctx, remaining);
    }
    let mut out = p.clone();
    match &mut out {
        GP::Join { left, right }
        | GP::Union { left, right }
        | GP::Minus { left, right }
        | GP::LeftJoin { left, right, .. } => {
            **left = lower_bounded(store, left, ctx, remaining)?;
            **right = lower_bounded(store, right, ctx, remaining)?;
        }
        GP::Filter { inner, .. }
        | GP::Extend { inner, .. }
        | GP::OrderBy { inner, .. }
        | GP::Project { inner, .. }
        | GP::Distinct { inner }
        | GP::Reduced { inner }
        | GP::Slice { inner, .. }
        | GP::Group { inner, .. } => **inner = lower_bounded(store, inner, ctx, remaining)?,
        _ => return Err(invalid("unsupported enclosing algebra")),
    }
    Ok(out)
}

fn graph(
    store: &Store,
    name: &NamedNodePattern,
    inner: &GP,
    ctx: &TemporalContext,
    remaining: &mut usize,
) -> Result<GP> {
    if let NamedNodePattern::NamedNode(iri) = name {
        let mut ids = store.lookup_all(iri.as_str())?;
        if let Some(visible) = &ctx.named_dataset {
            ids.retain(|id| visible.contains(id));
        }
        let scoped = TemporalContext {
            graph: GraphScope::Named(ids),
            ..ctx.clone()
        };
        return Ok(GP::Graph {
            name: name.clone(),
            inner: Box::new(lower_bounded(store, inner, &scoped, remaining)?),
        });
    }
    let NamedNodePattern::Variable(var) = name else {
        unreachable!()
    };
    let mut branches = Vec::new();
    for g in store.list_graphs(None, None)? {
        super::pattern_util::check_eval_budget(ctx, 0, 0)?;
        if g.g == 0
            || ctx
                .named_dataset
                .as_ref()
                .is_some_and(|ids| !ids.contains(&g.g))
            || (ctx.named_dataset.is_none()
                && crate::store::inferred::is_inferred_graph_iri(&g.iri))
        {
            continue;
        }
        let node = NamedNode::new(g.iri).map_err(|_| invalid("invalid graph IRI"))?;
        let scoped = TemporalContext {
            graph: GraphScope::Named(vec![g.g]),
            ..ctx.clone()
        };
        let branch = GP::Graph {
            name: NamedNodePattern::NamedNode(node.clone()),
            inner: Box::new(lower_bounded(store, inner, &scoped, remaining)?),
        };
        // Bind outside the inner projection, as GRAPH ?g normally does.
        branches.push(join(
            branch,
            GP::Values {
                variables: vec![var.clone()],
                bindings: vec![vec![Some(GroundTerm::NamedNode(node))]],
            },
        ));
    }
    Ok(branches
        .into_iter()
        .reduce(|left, right| GP::Union {
            left: Box::new(left),
            right: Box::new(right),
        })
        .unwrap_or_else(|| GP::Values {
            variables: vec![var.clone()],
            bindings: vec![],
        }))
}

struct TextPattern<'a> {
    matched: &'a TriplePattern,
    query: &'a Literal,
    variables: Vec<spargebra::term::Variable>,
    scores: usize,
}

pub(super) fn validate_patterns(patterns: &[TriplePattern]) -> Result<()> {
    if patterns
        .iter()
        .any(|p| predicate(p, MATCH) || predicate(p, SCORE))
    {
        prepare(patterns)?;
    }
    Ok(())
}

fn prepare(patterns: &[TriplePattern]) -> Result<TextPattern<'_>> {
    let matches: Vec<_> = patterns.iter().filter(|p| predicate(p, MATCH)).collect();
    if matches.len() != 1 {
        return Err(invalid(
            "require exactly one textMatch per basic graph pattern",
        ));
    }
    let tp = matches[0];
    let TermPattern::Literal(query) = &tp.object else {
        return Err(invalid("query must be a constant string"));
    };
    if query.language().is_some()
        || query.datatype().as_str() != "http://www.w3.org/2001/XMLSchema#string"
    {
        return Err(invalid("query must be a plain string"));
    }
    if !matches!(
        tp.subject,
        TermPattern::Variable(_) | TermPattern::NamedNode(_)
    ) {
        return Err(invalid("subject must be a variable or IRI"));
    }
    let mut variables = Vec::new();
    if let TermPattern::Variable(v) = &tp.subject {
        variables.push(v.clone());
    }
    let mut scores = 0;
    for score in patterns.iter().filter(|p| predicate(p, SCORE)) {
        if score.subject != tp.subject {
            return Err(invalid("textScore must share the textMatch subject"));
        }
        let TermPattern::Variable(v) = &score.object else {
            return Err(invalid("score must be a variable"));
        };
        if variables.contains(v) {
            return Err(invalid("score variable must be distinct"));
        }
        variables.push(v.clone());
        scores += 1;
    }
    Ok(TextPattern {
        matched: tp,
        query,
        variables,
        scores,
    })
}

fn bgp(
    store: &Store,
    patterns: &[TriplePattern],
    ctx: &TemporalContext,
    remaining: &mut usize,
) -> Result<GP> {
    let TextPattern {
        matched: tp,
        query,
        variables,
        scores,
    } = prepare(patterns)?;
    let graphs = match &ctx.graph {
        GraphScope::Default(ids) | GraphScope::Named(ids) => ids,
        GraphScope::AnyNamed { .. } => return Err(invalid("unresolved graph scope")),
    };
    let cap = *remaining;
    // The enclosing query owns the SQLite handler. Do not replace or clear it
    // with the independent /search timeout guard.
    let (hits, bound) = store.keyword_search_inner(
        (query.value(), None),
        cap.saturating_add(1),
        ctx.valid_at.as_deref(),
        None,
        graphs,
    )?;
    if bound.is_some() {
        return Err(invalid("keyword ranking is incomplete"));
    }
    if hits.len() > cap {
        return Err(Error::QueryComplexity { limit: cap });
    }
    *remaining -= hits.len();
    let mut bindings = Vec::new();
    for (i, hit) in hits.into_iter().enumerate() {
        super::pattern_util::check_eval_budget(ctx, i, bindings.len())?;
        let iri = store.resolve(hit.matched.entity_id)?;
        let mut row = Vec::new();
        match &tp.subject {
            TermPattern::NamedNode(n) if n.as_str() != iri => continue,
            TermPattern::Variable(_) => row.push(Some(GroundTerm::NamedNode(
                NamedNode::new(iri).map_err(|_| invalid("invalid entity IRI"))?,
            ))),
            _ => {}
        }
        for _ in 0..scores {
            row.push(Some(GroundTerm::Literal(Literal::from(hit.matched.score))));
        }
        bindings.push(row);
    }
    let values = GP::Values {
        variables,
        bindings,
    };
    let rest: Vec<_> = patterns
        .iter()
        .filter(|p| !predicate(p, MATCH) && !predicate(p, SCORE))
        .cloned()
        .collect();
    Ok(if rest.is_empty() {
        values
    } else {
        join(values, GP::Bgp { patterns: rest })
    })
}
