//! Recognize subject-partitioned groups. Only the edge source can affect
//! its contribution. Other graph lookups must remain fixed across a delta.
use super::*;
use spargebra::term::{NamedNodePattern as N, TermPattern as T};

pub(super) struct Plan {
    pub members: P,
    pub subject: Variable,
    pub distinct: Variable,
    pub sorted: P,
    pub order: Vec<Variable>,
    pub target: Variable,
    pub source: Variable,
    pub key: Variable,
    pub edges: P,
    pub frozen: HashSet<String>,
    pub graphs: HashSet<String>,
    pub limit: usize,
}

fn count(group: &P) -> Option<(&P, Variable)> {
    let P::Group {
        inner, aggregates, ..
    } = group
    else {
        return None;
    };
    let [
        (
            _,
            A::FunctionCall {
                expr: E::Variable(v),
                name: F::Count,
                distinct: true,
            },
        ),
    ] = aggregates.as_slice()
    else {
        return None;
    };
    Some((inner, v.clone()))
}

impl Plan {
    pub fn parse(p: &mut P) -> Option<Self> {
        if !deterministic(p) {
            return None;
        }
        let mut parts = vec![];
        visit(p, &mut |node, vars, ordered| {
            parts.push((node.clone(), vars.to_vec(), ordered));
            Ok(true)
        })
        .ok()?
        .then_some(())?;
        let [(total, _, false), (group, vars, true)] = parts.as_mut_slice() else {
            return None;
        };
        let (members, distinct) = count(total)?;
        let target = vars.first()?.clone();
        let P::Slice {
            start: 0,
            length: Some(limit),
            inner,
        } = driver(group)?
        else {
            return None;
        };
        let limit = *limit;
        if !(1..=64).contains(&limit) {
            return None;
        }
        let P::Project { inner, .. } = inner.as_ref() else {
            return None;
        };
        let P::OrderBy { expression, inner } = inner.as_ref() else {
            return None;
        };
        let order = expression
            .iter()
            .map(|e| match e {
                OrderExpression::Asc(E::Variable(v)) => Some(v.clone()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if order.is_empty() {
            return None;
        }
        let P::Extend {
            inner,
            variable,
            expression: E::Variable(subject),
        } = inner.as_ref()
        else {
            return None;
        };
        if variable != &target {
            return None;
        }
        let sorted = inner.as_ref().clone();
        let subject = subject.clone();
        let (edges, key) = count(group)?;
        let mut edges = edges.clone();
        let mut frozen = HashSet::new();
        let mut graphs = HashSet::new();
        if !partition(members, &subject, &mut graphs, &mut frozen, false)
            || !partition(&sorted, &subject, &mut graphs, &mut frozen, false)
        {
            return None;
        }
        let source = edge_body(&mut edges, &target, &mut graphs, &mut frozen)?;
        Some(Self {
            members: members.clone(),
            subject,
            distinct,
            sorted,
            order,
            target,
            source,
            key,
            edges,
            frozen,
            graphs,
            limit,
        })
    }
}

// Every non-static operand binds the partition key. MINUS can also
// subtract a fixed relation (e.g. an overlay keyed by a different column).
fn partition(
    p: &P,
    s: &Variable,
    g: &mut HashSet<String>,
    fixed: &mut HashSet<String>,
    named: bool,
) -> bool {
    match p {
        P::Graph {
            name: N::NamedNode(n),
            inner,
        } => {
            g.insert(n.as_str().into());
            partition(inner, s, g, fixed, true)
        }
        P::Bgp { patterns } => {
            named
                && !patterns.is_empty()
                && patterns.iter().all(|t| {
                    matches!(&t.subject,T::Variable(v) if v==s)
                        && matches!(t.predicate, N::NamedNode(_))
                        && !matches!(&t.object,T::Variable(v) if v==s)
                })
        }
        P::Project { inner, variables } => {
            variables.contains(s) && partition(inner, s, g, fixed, named)
        }
        P::Group {
            inner, variables, ..
        } => variables == std::slice::from_ref(s) && partition(inner, s, g, fixed, named),
        P::Filter { inner, .. } => partition(inner, s, g, fixed, named),
        P::Extend {
            inner, variable, ..
        } => variable != s && partition(inner, s, g, fixed, named),
        P::Join { left, right } | P::LeftJoin { left, right, .. } | P::Union { left, right } => {
            partition(left, s, g, fixed, named) && partition(right, s, g, fixed, named)
        }
        P::Minus { left, right } => {
            partition(left, s, g, fixed, named)
                && (static_graph(right, fixed) || partition(right, s, g, fixed, named))
        }
        _ => false,
    }
}

fn static_graph(p: &P, fixed: &mut HashSet<String>) -> bool {
    if let P::Graph {
        name: N::NamedNode(n),
        inner,
    } = p
        && matches!(**inner, P::Bgp { .. })
    {
        fixed.insert(n.as_str().into());
        true
    } else {
        false
    }
}

// Strip the page from a left-deep optional edge expansion. A source
// lookup must be keyed by the source or its direct COALESCE alias.
fn edge_body(
    p: &mut P,
    t: &Variable,
    g: &mut HashSet<String>,
    fixed: &mut HashSet<String>,
) -> Option<Variable> {
    let mut cursor = p;
    let mut owners = vec![];

    loop {
        match cursor {
            P::LeftJoin {
                left,
                right,
                expression: None,
            } if matches!(**left, P::Slice { .. }) => {
                let mut source = None;
                if !edge(right, t, &mut source, g, false) {
                    return None;
                }
                let s = source?;
                for owner in owners {
                    if owner != s {
                        return None;
                    }
                }
                *cursor = right.as_ref().clone();
                return Some(s);
            }
            P::LeftJoin {
                left,
                right,
                expression: None,
            } if static_graph(right, fixed) => cursor = left,
            P::Extend {
                inner,
                expression,
                variable,
            } => {
                if let E::Coalesce(args) = expression
                    && let Some(E::Variable(first)) = args.first()
                {
                    for owner in &mut owners {
                        if owner == variable {
                            *owner = first.clone();
                        }
                    }
                }
                cursor = inner;
            }
            P::Join { left, right } if owner_lookup(right, g, &mut owners, false) => cursor = left,
            _ => return None,
        }
    }
}

fn owner_lookup(p: &P, g: &mut HashSet<String>, owners: &mut Vec<Variable>, named: bool) -> bool {
    match p {
        P::Union { left, right } => {
            owner_lookup(left, g, owners, named) && owner_lookup(right, g, owners, named)
        }
        P::Graph {
            name: N::NamedNode(n),
            inner,
        } => {
            g.insert(n.as_str().into());
            owner_lookup(inner, g, owners, true)
        }
        P::Extend {
            inner,
            expression: E::Literal(_),
            ..
        } => owner_lookup(inner, g, owners, named),
        P::Bgp { patterns } => patterns.iter().all(|pat| {
            if named
                && matches!(pat.predicate, N::NamedNode(_))
                && let T::Variable(s) = &pat.subject
            {
                owners.push(s.clone());
                true
            } else {
                false
            }
        }),
        _ => false,
    }
}

fn edge(
    p: &P,
    t: &Variable,
    s: &mut Option<Variable>,
    g: &mut HashSet<String>,
    named: bool,
) -> bool {
    match p {
        P::Union { left, right } => edge(left, t, s, g, named) && edge(right, t, s, g, named),
        P::Graph {
            name: N::NamedNode(n),
            inner,
        } => {
            g.insert(n.as_str().into());
            edge(inner, t, s, g, true)
        }
        P::Extend {
            inner,
            expression: E::Literal(_),
            ..
        } => edge(inner, t, s, g, named),
        P::Bgp { patterns } => {
            named
                && patterns.len() == 1
                && matches!((&patterns[0].subject,&patterns[0].predicate,&patterns[0].object),
            (T::Variable(v),N::NamedNode(_),T::Variable(o)) if v!=t && o==t && s.get_or_insert(v.clone())==v)
        }
        _ => false,
    }
}

// Restrict the partition at the leaves, including both sides of MINUS.
// Keep the subject binding in the output and the original graph scope.
pub(super) fn restrict(p: &mut P, s: &Variable, n: &NamedNode) {
    match p {
        P::Bgp { patterns }
            if !patterns.is_empty()
                && patterns
                    .iter()
                    .all(|t| matches!(&t.subject,T::Variable(v) if v==s)) =>
        {
            for pat in patterns.iter_mut() {
                pat.subject = T::NamedNode(n.clone());
            }
            *p = P::Extend {
                inner: Box::new(p.clone()),
                variable: s.clone(),
                expression: E::NamedNode(n.clone()),
            };
        }
        P::Union { left, right }
        | P::Join { left, right }
        | P::LeftJoin { left, right, .. }
        | P::Minus { left, right } => {
            restrict(left, s, n);
            restrict(right, s, n);
        }
        P::Graph { inner, .. }
        | P::Extend { inner, .. }
        | P::Group { inner, .. }
        | P::Project { inner, .. }
        | P::Filter { inner, .. } => restrict(inner, s, n),
        _ => {}
    }
}

// The graph on a cross-subject anti-join or optional lookup is immutable
// across accepted deltas. Even an empty result can be expensive to repeat:
// a value-first index can visit every other graph's matching assertions.
impl Plan {
    pub fn freeze_lookups(&mut self, store: &Store, ctx: &TemporalContext) -> Option<()> {
        let mut budget = 4usize << 20;
        for p in [&mut self.members, &mut self.sorted, &mut self.edges] {
            freeze(p, store, ctx, &self.frozen, &mut budget)?;
        }
        Some(())
    }
}

fn freeze(
    p: &mut P,
    store: &Store,
    ctx: &TemporalContext,
    fixed: &HashSet<String>,
    budget: &mut usize,
) -> Option<()> {
    match p {
        P::Minus { left, right } | P::LeftJoin { left, right, .. } => {
            freeze(left, store, ctx, fixed, budget)?;
            if let P::Graph {
                name: N::NamedNode(n),
                inner,
            } = right.as_ref()
                && fixed.contains(n.as_str())
                && matches!(**inner, P::Bgp { .. })
            {
                let (rows, vars) = eval_pattern(store, right, ctx).ok()?;
                if rows.len() > 4096 {
                    return None;
                }
                let mut bindings = Vec::with_capacity(rows.len());
                for mut row in rows {
                    let mut cells = Vec::with_capacity(vars.len());
                    for var in &vars {
                        let term = match row.remove(var)? {
                            Value::Ref(id) => {
                                let iri = store.resolve(id).ok()?;
                                *budget = budget.checked_sub(iri.len() + 64)?;
                                GroundTerm::NamedNode(NamedNode::new_unchecked(iri))
                            }
                            Value::Str(s) => {
                                *budget = budget.checked_sub(s.len() + 64)?;
                                GroundTerm::Literal(Literal::from(s))
                            }
                            _ => return None,
                        };
                        cells.push(Some(term));
                    }
                    bindings.push(cells);
                }
                **right = P::Values {
                    variables: vars.into_iter().map(Variable::new_unchecked).collect(),
                    bindings,
                };
            } else {
                freeze(right, store, ctx, fixed, budget)?;
            }
        }
        P::Union { left, right } | P::Join { left, right } => {
            freeze(left, store, ctx, fixed, budget)?;
            freeze(right, store, ctx, fixed, budget)?;
        }
        P::Graph { inner, .. }
        | P::Extend { inner, .. }
        | P::Group { inner, .. }
        | P::Project { inner, .. }
        | P::Filter { inner, .. } => freeze(inner, store, ctx, fixed, budget)?,
        _ => {}
    }
    Some(())
}
