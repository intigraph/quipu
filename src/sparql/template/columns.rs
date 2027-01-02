//! The columns of a `*`, in the order that they have for the real values.
//!
//! The parser turns `SELECT *` into the names in scope, each one once and sorted
//! by name. A name that holds a param sorts by its marker in the marked query,
//! and by its value in the query that runs. So the columns of a `*` are sorted
//! again by the names with the values in them.
//!
//! Columns that the author wrote are never touched: their order is a part of the
//! question. In the parsed query both are only a list of names, so the parser is
//! asked which is which, and no rule is guessed here. Each `*` in the text is
//! replaced by a name that nothing else uses, and the text is parsed again. The
//! lists that hold this name came from a `*`. `ASK` and `CONSTRUCT` name no
//! columns, and the parser gives the whole pattern those of a `*`.
//!
//! If a `*` is not found, its columns stay as they are. Then a good question may
//! be refused, but no change can be hidden.
use spargebra::Query;
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use spargebra::term::Variable;

use super::canonical::{Values, filled};

/// Sort the columns of every `*` in `query`, which was parsed from `marked`.
/// `parse` reads a text as `marked` was read. It is called only if the name of a
/// column holds a marker.
pub(super) fn sort_stars(
    query: &mut Query,
    marked: &str,
    values: &Values,
    parse: impl FnOnce(&str) -> Option<Query>,
) {
    let (mut lists, mut holds_marker) = (0, false);
    each_list(query, &mut |columns| {
        lists += 1;
        holds_marker |= columns.iter().any(|v| filled(values, v.as_str()).is_some());
    });
    if !holds_marker {
        return;
    }
    let mut stars = vec![false; lists];
    if let Some((name, text)) = named_stars(marked)
        && let Some(mut named) = parse(&text)
    {
        let mut found = Vec::new();
        each_list(&mut named, &mut |columns| {
            found.push(matches!(&columns[..], [only] if only.as_str() == name));
        });
        if found.len() == lists {
            stars = found;
        }
    }
    if matches!(query, Query::Ask { .. } | Query::Construct { .. }) {
        stars[0] = true; // The list of the whole pattern is visited first.
    }
    let mut stars = stars.into_iter();
    each_list(query, &mut |columns| {
        if stars.next() == Some(true) {
            let real =
                |v: &Variable| filled(values, v.as_str()).unwrap_or_else(|| v.as_str().to_string());
            columns.sort_by_cached_key(real);
            // Two names can become one through their values.
            columns.dedup_by(|a, b| real(a) == real(b));
        }
    });
}

/// Give `DESCRIBE` the column order of the query inside it, if that one has the
/// same columns.
///
/// A `DESCRIBE <a> <b>` that is written anew is a `DESCRIBE *` around a query
/// with two columns, whose names the parser made up. So the `*` sorts them at
/// random. What is described is a set, and the inner order is still compared.
pub(super) fn order_described(query: &mut Query) {
    if let Query::Describe { pattern, .. } = query
        && let Some((columns, inner)) = projection(pattern)
        && let Some((inner, _)) = projection(inner)
    {
        let sorted = |columns: &Vec<Variable>| {
            let mut columns = columns.clone();
            columns.sort();
            columns
        };
        if sorted(columns) == sorted(inner) {
            columns.clone_from(inner);
        }
    }
}

/// The outermost list of columns of `pattern`, and the pattern below it.
fn projection(pattern: &mut GraphPattern) -> Option<(&mut Vec<Variable>, &mut GraphPattern)> {
    match pattern {
        GraphPattern::Project { inner, variables } => Some((variables, inner)),
        GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => projection(inner),
        _ => None,
    }
}

/// `text` with a new name in place of each `*` that can stand for columns, and
/// that name. `None` if there is no such `*`.
///
/// One in a string or in `COUNT(DISTINCT *)` is replaced as well. That changes
/// no list of columns.
fn named_stars(text: &str) -> Option<(String, String)> {
    const BEFORE: [&str; 4] = ["SELECT", "DISTINCT", "REDUCED", "DESCRIBE"];
    let name = (0..)
        .map(|n| format!("columns{n}"))
        .find(|name| !text.contains(name.as_str()))?;
    let bytes = text.as_bytes();
    let in_name = |c: u8| c.is_ascii_alphanumeric() || b"_?$:-.".contains(&c) || c >= 0x80;
    let mut out = String::new();
    let (mut at, mut copied) = (0, 0);
    while at < bytes.len() {
        let word = BEFORE.iter().find(|word| {
            let found = bytes.get(at..at + word.len());
            found.is_some_and(|found| found.eq_ignore_ascii_case(word.as_bytes()))
        });
        let Some(word) = word.filter(|_| at == 0 || !in_name(bytes[at - 1])) else {
            at += 1;
            continue;
        };
        at = skip_space(bytes, at + word.len());
        if bytes.get(at) == Some(&b'*') {
            out.push_str(&text[copied..at]);
            out.push_str(&format!("?{name} "));
            at += 1;
            copied = at;
        }
    }
    (copied > 0).then(|| (name, out + &text[copied..]))
}

/// The first place from `at` on that is in no space and no comment.
fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while let Some(c) = bytes.get(at) {
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => at += 1,
            b'#' => {
                let rest = &bytes[at..];
                let end = rest.iter().position(|c| matches!(c, b'\n' | b'\r'));
                at += end.unwrap_or(rest.len());
            }
            _ => break,
        }
    }
    at
}

type Visit<'a> = dyn FnMut(&mut Vec<Variable>) + 'a;

/// Call `visit` with each list of columns in `query`, always in the same order.
fn each_list(query: &mut Query, visit: &mut Visit<'_>) {
    let (Query::Select { pattern, .. }
    | Query::Construct { pattern, .. }
    | Query::Describe { pattern, .. }
    | Query::Ask { pattern, .. }) = query;
    in_pattern(pattern, visit);
}

fn in_pattern(pattern: &mut GraphPattern, visit: &mut Visit<'_>) {
    match pattern {
        GraphPattern::Project { inner, variables } => {
            visit(variables);
            in_pattern(inner, visit);
        }
        GraphPattern::Join { left, right }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => {
            in_pattern(left, visit);
            in_pattern(right, visit);
        }
        #[cfg(feature = "shacl")]
        GraphPattern::Lateral { left, right } => {
            in_pattern(left, visit);
            in_pattern(right, visit);
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            in_pattern(left, visit);
            in_pattern(right, visit);
            expression.iter_mut().for_each(|e| in_expression(e, visit));
        }
        GraphPattern::Filter { expr, inner } => {
            in_pattern(inner, visit);
            in_expression(expr, visit);
        }
        GraphPattern::Extend {
            inner, expression, ..
        } => {
            in_pattern(inner, visit);
            in_expression(expression, visit);
        }
        GraphPattern::OrderBy { inner, expression } => {
            in_pattern(inner, visit);
            for OrderExpression::Asc(e) | OrderExpression::Desc(e) in expression {
                in_expression(e, visit);
            }
        }
        GraphPattern::Group {
            inner, aggregates, ..
        } => {
            in_pattern(inner, visit);
            for (_, aggregate) in aggregates {
                if let AggregateExpression::FunctionCall { expr, .. } = aggregate {
                    in_expression(expr, visit);
                }
            }
        }
        GraphPattern::Graph { inner, .. }
        | GraphPattern::Service { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => in_pattern(inner, visit),
        // No list of columns. A node that this build does not know is refused by
        // the comparison.
        _ => {}
    }
}

fn in_expression(expression: &mut Expression, visit: &mut Visit<'_>) {
    match expression {
        Expression::Exists(pattern) => in_pattern(pattern, visit),
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => {}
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
        | Expression::Divide(a, b) => {
            in_expression(a, visit);
            in_expression(b, visit);
        }
        Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
            in_expression(a, visit);
        }
        Expression::In(a, list) => {
            in_expression(a, visit);
            list.iter_mut().for_each(|e| in_expression(e, visit));
        }
        Expression::If(a, b, c) => {
            in_expression(a, visit);
            in_expression(b, visit);
            in_expression(c, visit);
        }
        Expression::Coalesce(list) | Expression::FunctionCall(_, list) => {
            list.iter_mut().for_each(|e| in_expression(e, visit));
        }
    }
}
