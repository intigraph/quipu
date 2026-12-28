//! Definition-time checks for the write guard's literal `$target` substitution.
use crate::sparql_structure::{iri_end, parse_query, skip_string};
use crate::{Error, Result, sparql::sparql_parser};

/// Action policies can also carry instructions for a human or a structural rule.
/// Recognize query syntax without treating "Ask the owner first" as SPARQL.
fn executable(text: &str) -> bool {
    let text = trivia(text);
    let end = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let rest = trivia(rest);
    match word.to_ascii_uppercase().as_str() {
        "PREFIX" | "BASE" => rest.contains('<') && rest.contains('{'),
        "ASK" => rest.contains('{') || rest.starts_with(['?', '$']),
        "SELECT" | "CONSTRUCT" | "DESCRIBE" => {
            rest.contains('{') || rest.starts_with(['?', '$', '*', '(', '<'])
        }
        _ => false,
    }
}

fn trivia(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        if !text.starts_with('#') {
            return text;
        }
        text = &text[text.find(['\r', '\n']).unwrap_or(text.len())..];
    }
}

pub(super) fn validate(iri: &str, field: &str, text: &str) -> Result<()> {
    if field == "claim" && !executable(text) {
        return Ok(());
    }
    check(text).map_err(|why| Error::PolicyDenied(format!(
        "policy '{iri}' {field}: {why}. Use a SPARQL ASK with a standalone $target, e.g. ASK {{ $target <urn:example:p> ?o }}"
    )))
}

/// The parser treats ?target and $target as the same variable. Check spelling
/// before parsing the exact form the guard would run with a sample entity.
pub(super) fn check(text: &str) -> std::result::Result<(), String> {
    crate::sparql_structure::check(text).map_err(|e| e.to_string())?;
    let b = text.as_bytes();
    let mut i = 0;
    let mut found = false;
    while i < b.len() {
        match b[i] {
            b'#' => {
                i += b[i..]
                    .iter()
                    .position(|c| matches!(c, b'\r' | b'\n'))
                    .unwrap_or(b.len() - i);
            }
            q @ (b'"' | b'\'') => i = skip_string(b, i, q),
            b'<' => i = iri_end(b, i).map_or(i + 1, |end| end + 1),
            sigil @ (b'?' | b'$') if b[i + 1..].starts_with(b"target") => {
                let name = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || !c.is_ascii();
                let suffix = b.get(i + 7).is_some_and(name);
                if sigil == b'?' {
                    if !suffix {
                        return Err("?target is an unbound variable".into());
                    }
                } else {
                    if suffix || (i > 0 && name(&b[i - 1])) {
                        return Err("ambiguous $target token".into());
                    }
                    found = true;
                }
                i += 7;
            }
            _ => i += 1,
        }
    }
    if !found {
        return Err("missing $target outside literals, IRIs and comments".into());
    }
    let bound = text.replace("$target", "<urn:example:target>");
    match parse_query(sparql_parser(), &bound).map_err(|e| e.to_string())? {
        Ok(spargebra::Query::Ask { .. }) => Ok(()),
        Ok(_) => Err("expected ASK query".into()),
        Err(e) => Err(format!("invalid bound query ({e})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_claims_require_an_unambiguous_bound_ask() {
        for text in [
            "ASK { ?s ?p ?o }",
            "ASK { $target <p> ?target }",
            "ASK { $targeta <Doc> }",
            "ASK { ?s <p> '$target' }",
            "ASK { ?s <p> ?o } # $target",
            "ASK { <$target> <p> ?o }",
            "ASK { $target <p> }",
            "SELECT * WHERE { $target <p> ?o }",
            "# header\nPREFIX x: <urn:x:> ASK { ?target x:p ?o }",
            "BASE <http://ex/> ASK { $target <p> ?target }",
        ] {
            assert!(validate("p", "claim", text).is_err(), "{text}");
        }
    }

    #[test]
    fn scoped_queries_and_descriptive_claims_remain_valid() {
        for text in [
            "Ask the owner first",
            "Ask where the ticket is filed",
            "Document $target before editing",
            "c",
            "ASK{$target <p> ?o}",
            "PREFIX x: <urn:x:> ask WHERE { GRAPH ?g { $target x:p ?targetLabel } }",
            "ASK { FILTER NOT EXISTS { $target <p> '?target' } } # ?target",
            "ASK { $target <p> $target }",
        ] {
            validate("p", "claim", text).unwrap();
        }
    }
}
