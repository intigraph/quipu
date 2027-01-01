//! Putting caller values into SPARQL text: string escaping, and filling the
//! `{param}` placeholders of a query template.
use std::collections::BTreeMap;
use std::ops::Range;

use crate::sparql_structure::{iri_end, skip_string};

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
    let mut out = String::with_capacity(template.len());
    let mut copied = 0;
    for (range, name) in placeholders(template) {
        if let Some(value) = values.get(name) {
            out.push_str(&template[copied..range.start]);
            out.push_str(value);
            copied = range.end;
        }
    }
    out.push_str(&template[copied..]);
    out
}

/// The first string in `template` that holds a placeholder and touches another
/// quote character, before or after it.
///
/// An empty value would join its two quotes with that neighbour: `'{t}''y'`
/// becomes `'''y'`, which opens a long string and moves the start or the end
/// of every string behind it.
pub(crate) fn touching_string(template: &str) -> Option<&str> {
    // Ordinary values, of the same length so that the ranges stay true.
    let mut text = template.as_bytes().to_vec();
    let found = placeholders(template);
    for (range, _) in &found {
        text[range.clone()].fill(b'x');
    }
    let quote = |i: usize| matches!(text.get(i), Some(b'\'' | b'"'));
    let mut i = 0;
    while i < text.len() {
        let start = i;
        match text[i] {
            b'#' => {
                while i < text.len() && !matches!(text[i], b'\r' | b'\n') {
                    i += 1;
                }
            }
            b'<' => i = iri_end(&text, i).map_or(i + 1, |end| end + 1),
            // An escape in a prefixed name.
            b'\\' => i += 2,
            q @ (b'\'' | b'"') => {
                i = skip_string(&text, i, q);
                if i >= text.len() && text[start..].starts_with(&[q, q, q]) {
                    // Three quotes that open no long string: an empty one first.
                    i = start + 2;
                }
                let holds = found
                    .iter()
                    .any(|(range, _)| (start..i).contains(&range.start));
                if holds && (quote(i) || start.checked_sub(1).is_some_and(quote)) {
                    return Some(&template[start..i]);
                }
            }
            _ => i += 1,
        }
    }
    None
}
