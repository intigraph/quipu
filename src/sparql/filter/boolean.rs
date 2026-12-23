//! Boolean builtins for FILTER predicates.
use super::{
    Bindings, Error, Evaluation, Expression, Function, Result, Value, build_regex, eval_value,
    lang_matches, value_to_string,
};

/// Unsupported predicates must fail instead of matching every row.
pub(super) fn eval_bool_function(
    store: &Evaluation<'_>,
    func: &Function,
    args: &[Expression],
    row: &Bindings,
) -> Result<bool> {
    let str_arg = |i: usize| -> Option<String> {
        args.get(i)
            .and_then(|e| eval_value(store, e, row))
            .and_then(|v| value_to_string(store, &v))
    };
    Ok(match func {
        Function::Contains => match (str_arg(0), str_arg(1)) {
            (Some(h), Some(n)) => h.contains(&n),
            _ => false,
        },
        Function::StrStarts => match (str_arg(0), str_arg(1)) {
            (Some(h), Some(n)) => h.starts_with(&n),
            _ => false,
        },
        Function::StrEnds => match (str_arg(0), str_arg(1)) {
            (Some(h), Some(n)) => h.ends_with(&n),
            _ => false,
        },
        Function::Regex => return eval_regex(store, args, row),
        Function::LangMatches => match (str_arg(0), str_arg(1)) {
            (Some(tag), Some(range)) => lang_matches(&tag, &range),
            _ => false,
        },
        Function::IsIri => {
            matches!(
                args.first().and_then(|e| eval_value(store, e, row)),
                Some(Value::Ref(_))
            )
        }
        Function::IsBlank => matches!(
            args.first().and_then(|e| eval_value(store, e, row)),
            Some(Value::Str(value)) if value.starts_with("_:quipu-query-")
        ),
        // Lang and Typed are literals too. Listing the non-literal variants and
        // negating keeps this correct the next time a variant is added, instead
        // of silently answering "false" for it.
        Function::IsLiteral => matches!(
            args.first().and_then(|e| eval_value(store, e, row)),
            Some(v) if !matches!(v, Value::Ref(_) | Value::Triple(_))
        ),
        // Numeric Typed literals (xsd:long, xsd:decimal, …) are numeric — they
        // only became `Typed` instead of `Int`/`Float` so their datatype IRI
        // would survive. `as_f64` is the one place that knows which they are.
        Function::IsNumeric => args
            .first()
            .and_then(|e| eval_value(store, e, row))
            .is_some_and(|v| v.as_f64().is_some()),
        other => {
            return Err(Error::InvalidValue(format!(
                "unsupported FILTER function: {other:?}"
            )));
        }
    })
}

/// Evaluate `REGEX(text, pattern [, flags])` with a real regex engine.
///
/// Replaces the old substring-only stub. An invalid pattern or unsupported flag
/// is an error (fail loud), never a silent partial match. SPARQL flags i/s/m/x
/// map to the corresponding inline regex flags.
fn eval_regex(store: &Evaluation<'_>, args: &[Expression], row: &Bindings) -> Result<bool> {
    let arg_str = |i: usize| -> Option<String> {
        args.get(i)
            .and_then(|e| eval_value(store, e, row))
            .and_then(|v| value_to_string(store, &v))
    };
    // Unbound text or pattern → no match (cannot evaluate, but not an error).
    let (Some(text), Some(pattern)) = (arg_str(0), arg_str(1)) else {
        return Ok(false);
    };
    let flags = arg_str(2).unwrap_or_default();
    let re = build_regex(&pattern, &flags)?;
    Ok(re.is_match(&text))
}
