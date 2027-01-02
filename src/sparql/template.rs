//! Putting caller values into SPARQL text: string escaping, and filling the
//! `{param}` placeholders of a query template.
use std::collections::BTreeMap;
use std::ops::Range;

mod canonical;
mod columns;
mod intended;
mod strings;
#[cfg(test)]
mod tests;
pub(crate) use intended::{Bound, Intended, Value, bind, dataset_mut};
pub(crate) use strings::{StringFault, string_faults};
#[cfg(test)]
pub(crate) use strings::{Token, tokens};

/// Escape `text` for the inside of a SPARQL string literal.
///
/// The result is safe in all four quote forms (`'…'`, `"…"`, `'''…'''`,
/// `"""…"""`) and reads back as exactly `text`. The caller supplies the quotes.
/// It is NOT an escape for an IRI: `\'` is a syntax error inside `<…>`.
pub(crate) fn escape_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// Every `{placeholder}` in `template`, in order, with the range it covers.
///
/// A placeholder is `{` + `[A-Za-z0-9_]+` + `}`. Everything else — most
/// importantly SPARQL's own group braces — is skipped.
///
/// ⚠️ **Advance by ONE on a non-match, never past the closing brace.** The
/// first `{` in `SELECT … WHERE { <{entity}> … }` is the WHERE group, whose
/// `}` is at the very end; skipping to it swallows the entire query body and
/// finds no placeholders at all. That is not a near-miss — it makes validation
/// vacuous on every realistic template, and it reported a correct query's
/// params as "declared but never used". Caught by the round-trip test.
pub(crate) fn placeholders(template: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(len) = template[i + 1..].find('}')
        {
            let name = &template[i + 1..i + 1 + len];
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                out.push((i..i + len + 2, name));
                i += len + 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Replace each placeholder that has a value, in ONE pass over the template.
///
/// Values are never scanned for placeholders. Filling one param after the other
/// would fill a `{name}` that arrived inside an earlier value, and so put text
/// escaped for one place into another: an IRI may hold an apostrophe, which
/// ends a `'…'` string. A placeholder with no value stays as it is.
pub(crate) fn fill(template: &str, values: &BTreeMap<&str, String>) -> String {
    fill_at(template, values).0
}

/// Where a value stands in a filled template, and its placeholder in the
/// template.
struct Filled {
    value: Range<usize>,
    placeholder: Range<usize>,
}

/// [`fill`], and the place of each value.
fn fill_at(template: &str, values: &BTreeMap<&str, String>) -> (String, Vec<Filled>) {
    let mut out = String::with_capacity(template.len());
    let mut filled = Vec::new();
    let mut copied = 0;
    for (range, name) in placeholders(template) {
        if let Some(value) = values.get(name) {
            out.push_str(&template[copied..range.start]);
            let start = out.len();
            out.push_str(value);
            copied = range.end;
            filled.push(Filled {
                value: start..out.len(),
                placeholder: range,
            });
        }
    }
    out.push_str(&template[copied..]);
    (out, filled)
}
