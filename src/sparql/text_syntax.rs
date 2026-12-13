//! Preserve path syntax that the parser otherwise lowers to ordinary triples.
use super::{sparql_parser, text_match::invalid, text_validate::reserved};
use crate::Result;
use spargebra::{Query, algebra::GraphPattern, term::NamedNodePattern};

pub(super) fn check(text: &str) -> Result<()> {
    let tokens = tokens(text);
    let Some(start) = tokens.iter().position(|(_, t)| {
        ["SELECT", "ASK", "CONSTRUCT", "DESCRIBE"]
            .iter()
            .any(|k| t.eq_ignore_ascii_case(k))
    }) else {
        return Ok(());
    };
    let prologue = &text[..tokens[start].0];
    for (i, (_, token)) in tokens.iter().enumerate().skip(start) {
        // Parentheses do not separate a path operator from its operand.
        let before = tokens[..i]
            .iter()
            .rev()
            .map(|(_, t)| *t)
            .find(|t| !matches!(*t, "(" | ")"));
        let after = tokens[i + 1..]
            .iter()
            .map(|(_, t)| *t)
            .find(|t| !matches!(*t, "(" | ")"));
        if ![before, after]
            .into_iter()
            .flatten()
            .any(|t| matches!(t, "/" | "|" | "^" | "!" | "+" | "*" | "?"))
        {
            continue;
        }
        if !(token.starts_with('<') || token.contains(':')) {
            continue;
        }
        // Resolve BASE, prefixes and escapes using the same parser as the query.
        let probe = format!("{prologue} SELECT * {{ ?s {token} ?o }}");
        if let Ok(Query::Select { pattern, .. }) = sparql_parser().parse_query(&probe)
            && reserved_predicate(&pattern)
        {
            return Err(invalid(
                "property paths over reserved text predicates are unsupported",
            ));
        }
    }
    Ok(())
}

fn reserved_predicate(p: &GraphPattern) -> bool {
    match p {
        GraphPattern::Project { inner, .. } => reserved_predicate(inner),
        GraphPattern::Bgp { patterns } => patterns.iter().any(
            |p| matches!(&p.predicate, NamedNodePattern::NamedNode(n) if reserved(n.as_str())),
        ),
        _ => false,
    }
}

fn tokens(text: &str) -> Vec<(usize, &str)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'#' => {
                while i < b.len() && !matches!(b[i], b'\r' | b'\n') {
                    i += 1;
                }
                continue;
            }
            q @ (b'\'' | b'"') => {
                i = crate::sparql_structure::skip_string(b, i, q);
            }
            b'<' if crate::sparql_structure::iri_end(b, i).is_some() => {
                i = crate::sparql_structure::iri_end(b, i).unwrap() + 1;
            }
            b'?' | b'$'
                if b.get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c >= 128) =>
            {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 128) {
                    i += 1;
                }
            }
            b'/' | b'|' | b'^' | b'!' | b'+' | b'*' | b'?' | b'(' | b')' | b'{' | b'}' | b';'
            | b',' | b'=' => i += 1,
            _ => {
                i += 1;
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !b"/|^!+*?(){};,=<>\"'".contains(&b[i])
                {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                    }
                    i += 1;
                }
            }
        }
        out.push((start, &text[start..i]));
    }
    out
}
