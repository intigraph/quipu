//! Explicit, bounded, transaction-time indexes for ordered subqueries.
//! Build inside a normal query snapshot. Keep the store borrow and the
//! dataset fixed for the lifetime of the index. Never reuse across writes.
use super::{Query, QueryResult, Result, Store, TemporalContext, pattern::eval_pattern};
use crate::Value;
use spargebra::{
    algebra::{
        AggregateExpression as A, AggregateFunction as F, Expression as E, Function,
        GraphPattern as P, OrderExpression,
    },
    term::{GroundTerm, Literal, NamedNode, Variable},
};
use std::collections::HashSet;

pub(crate) mod maintained;
mod plan;
type Row = Vec<Option<GroundTerm>>;

/// A covering prefix of a pinned ordered relation. The parent query still
/// executes, including graph-scoped hydration and response limits.
pub struct HistoricalPageIndex<'a> {
    store: &'a Store,
    text: String,
    ctx: TemporalContext,
    version: (u64, i64),
    width: usize,
    tables: Vec<Table>,
}

struct Table {
    ordered: bool,
    rows: Vec<Row>,
}

fn version(store: &Store) -> Result<(u64, i64)> {
    Ok((
        store.conn.total_changes(),
        store
            .conn
            .query_row("PRAGMA main.data_version", [], |row| row.get(0))?,
    ))
}

impl<'a> HistoricalPageIndex<'a> {
    /// Prepare at most `width` ordered keys and their distinct counts.
    /// Returns None for unsupported plans. Preparation pays for the scans.
    pub fn prepare(
        store: &'a Store,
        text: &str,
        ctx: &TemporalContext,
        width: usize,
    ) -> Result<Option<Self>> {
        if !(1..=64).contains(&width)
            || ctx.as_of_tx.is_none()
            || store.has_attachments()
            || !store.conn.is_autocommit()
            || ctx.valid_at.is_some()
            || ctx.entails_rdfs
            || ctx.string_narrows.is_some()
            || ctx.row_limit.is_some()
            || ctx.order_limit.is_some()
        {
            return Ok(None);
        }
        store.query_snapshot(|_| {
            let version = version(store)?;
            let mut tables = Vec::new();
            let mut supported = false;
            super::read_snapshot::with_query(store, text, ctx, |mut parsed, scoped, _| {
                if let Query::Select { pattern, .. } = &mut parsed
                    && deterministic(pattern)
                {
                    supported = visit(pattern, &mut |node, vars, ordered| {
                        let Some(table) = build(store, scoped, node, vars, ordered, width)? else {
                            return Ok(false);
                        };
                        tables.push(table);
                        Ok(true)
                    })?;
                }
                Ok(())
            })?;
            Ok(
                (supported && tables.iter().filter(|t| t.ordered).count() == 1).then(|| Self {
                    store,
                    text: text.into(),
                    ctx: ctx.clone(),
                    version,
                    width,
                    tables,
                }),
            )
        })?
    }

    /// Evaluate the original SELECT with a new offset and limit on its
    /// ordered subquery. Outside coverage or after a write use normal algebra.
    pub fn page(&self, offset: usize, limit: usize) -> Result<QueryResult> {
        self.store.query_snapshot(|_| {
            let indexed =
                offset.saturating_add(limit) <= self.width && version(self.store)? == self.version;
            super::read_snapshot::with_query(
                self.store,
                &self.text,
                &self.ctx,
                |mut parsed, _, ctx| {
                    let Query::Select { pattern, .. } = &mut parsed else {
                        unreachable!()
                    };
                    let mut tables = self.tables.iter();
                    visit(pattern, &mut |node, vars, ordered| {
                        let table = tables.next().expect("same parsed query");
                        if indexed {
                            let rows = if ordered {
                                table
                                    .rows
                                    .iter()
                                    .skip(offset)
                                    .take(limit)
                                    .cloned()
                                    .collect()
                            } else {
                                table.rows.clone()
                            };
                            *node = P::Values {
                                variables: vars.to_vec(),
                                bindings: rows,
                            };
                        } else if ordered {
                            let P::Slice { start, length, .. } = driver(node).unwrap() else {
                                unreachable!()
                            };
                            *start = offset;
                            *length = Some(limit);
                        }
                        Ok(true)
                    })?;
                    super::eval_parsed(self.store, parsed, ctx)
                },
            )
        })?
    }
}

// Only walk through unseeded outer operators. Never lift a table through
// GRAPH, FILTER, EXISTS, a join's right operand or a correlated expression.
fn visit(p: &mut P, f: &mut impl FnMut(&mut P, &[Variable], bool) -> Result<bool>) -> Result<bool> {
    match p {
        P::Project { inner, .. } | P::Extend { inner, .. } => visit(inner, f),
        P::Slice { inner, .. } if !ordered(inner) => visit(inner, f),
        P::Join { left, .. } => visit(left, f),
        P::Union { left, right } => Ok(visit(left, f)? && visit(right, f)?),
        P::Group {
            variables,
            aggregates,
            ..
        } if variables.len() <= 1
            && matches!(
                aggregates.as_slice(),
                [(
                    _,
                    A::FunctionCall {
                        name: F::Count,
                        distinct: true,
                        ..
                    }
                )]
            ) =>
        {
            let ordered = !variables.is_empty();
            let mut vars = variables.clone();
            vars.push(aggregates[0].0.clone());
            f(p, &vars, ordered)
        }
        P::Slice { inner, .. } => {
            let P::Project { variables, .. } = inner.as_ref() else {
                return Ok(false);
            };
            let vars = variables.clone();
            f(p, &vars, true)
        }
        _ => Ok(false),
    }
}

fn ordered(p: &P) -> bool {
    matches!(p,P::Project{inner,variables} if variables.len()==1 && matches!(**inner,P::OrderBy{..}))
}

// Each surviving row keeps the same group key. Joins and extensions are
// pointwise in the left input, so a distinct aggregate over one key cannot
// observe which other keys were selected.
fn driver(p: &mut P) -> Option<&mut P> {
    if matches!(p, P::Slice { .. }) {
        return Some(p);
    }
    let P::Group {
        inner, variables, ..
    } = p
    else {
        return None;
    };
    let [key] = variables.as_slice() else {
        return None;
    };
    let mut cursor = inner.as_mut();
    loop {
        if let P::Slice { inner, .. } = &*cursor {
            return (ordered(inner)
                && matches!(inner.as_ref(),P::Project{variables,..} if variables[0]==*key))
            .then_some(cursor);
        }
        cursor = match cursor {
            P::Extend {
                inner, variable, ..
            } if variable != key => inner,
            P::Join { left, .. } | P::LeftJoin { left, .. } => left,
            _ => return None,
        };
    }
}

fn build(
    store: &Store,
    ctx: &TemporalContext,
    p: &mut P,
    vars: &[Variable],
    is_ordered: bool,
    width: usize,
) -> Result<Option<Table>> {
    let mut keys = Vec::new();
    if is_ordered {
        let Some(slice) = driver(p) else {
            return Ok(None);
        };
        let P::Slice { start, length, .. } = slice else {
            return Ok(None);
        };
        *start = 0;
        *length = Some(width);
        let (rows, _) = eval_pattern(store, slice, ctx)?;
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        for row in rows {
            let Some(&Value::Ref(id)) = row.get(vars[0].as_str()) else {
                return Ok(None);
            };
            if id <= 0 || !seen.insert(id) {
                return Ok(None);
            }
            let iri = store.resolve(id)?;
            let Ok(node) = NamedNode::new(iri) else {
                return Ok(None);
            };
            keys.push(id);
            values.push(vec![Some(GroundTerm::NamedNode(node))]);
        }
        if vars.len() == 1 {
            return Ok(Some(Table {
                ordered: true,
                rows: values,
            }));
        }
        *slice = P::Values {
            variables: vec![vars[0].clone()],
            bindings: values,
        };
    }
    let (rows, _) = eval_pattern(store, p, ctx)?;
    if rows.len() != if is_ordered { keys.len() } else { 1 } {
        return Ok(None);
    }
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut cells = Vec::new();
        if is_ordered {
            if row.get(vars[0].as_str()) != Some(&Value::Ref(keys[i])) {
                return Ok(None);
            }
            cells.push(Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                store.resolve(keys[i])?,
            ))));
        }
        let Some(&Value::Int(n)) = row.get(vars.last().unwrap().as_str()) else {
            return Ok(None);
        };
        cells.push(Some(GroundTerm::Literal(Literal::from(n))));
        out.push(cells);
    }
    Ok(Some(Table {
        ordered: is_ordered,
        rows: out,
    }))
}

fn stable(e: &E) -> bool {
    match e {
        E::NamedNode(_) | E::Literal(_) | E::Variable(_) | E::Bound(_) => true,
        E::Or(a, b)
        | E::And(a, b)
        | E::Equal(a, b)
        | E::SameTerm(a, b)
        | E::LessOrEqual(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Greater(a, b)
        | E::Less(a, b)
        | E::Add(a, b)
        | E::Subtract(a, b)
        | E::Divide(a, b) => stable(a) && stable(b),
        E::Not(a) => stable(a),
        E::If(a, b, c) => stable(a) && stable(b) && stable(c),
        E::Coalesce(args)
        | E::FunctionCall(Function::Str | Function::IsLiteral | Function::Concat, args) => {
            args.iter().all(stable)
        }
        _ => false,
    }
}

fn deterministic(p: &P) -> bool {
    match p {
        P::Bgp { .. } | P::Values { .. } => true,
        P::Graph { inner, .. } | P::Project { inner, .. } | P::Slice { inner, .. } => {
            deterministic(inner)
        }
        P::Extend {
            inner, expression, ..
        }
        | P::Filter {
            inner,
            expr: expression,
        } => stable(expression) && deterministic(inner),
        P::Join { left, right } | P::Minus { left, right } | P::Union { left, right } => {
            deterministic(left) && deterministic(right)
        }
        P::LeftJoin {
            left,
            right,
            expression,
        } => expression.as_ref().is_none_or(stable) && deterministic(left) && deterministic(right),
        P::OrderBy { inner, expression } => {
            expression.iter().all(|e| {
                matches!(
                    e,
                    OrderExpression::Asc(E::Variable(_)) | OrderExpression::Desc(E::Variable(_))
                )
            }) && deterministic(inner)
        }
        P::Group {
            inner, aggregates, ..
        } => {
            aggregates.iter().all(|(_, a)| {
                matches!(
                    a,
                    A::FunctionCall {
                        name: F::Count | F::Min | F::Sample,
                        expr: E::Variable(_),
                        ..
                    }
                )
            }) && deterministic(inner)
        }
        _ => false,
    }
}
