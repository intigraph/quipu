//! Rendering an `iri` param that a template uses as a whole IRI.
//!
//! A bare id such as `item-42` would bind the relative IRI `<item-42>`, which
//! matches nothing, so the query would answer an empty, well-formed result for
//! a caller error. Such values are refused with a named error instead.

use super::named_query::ParamKind;
use crate::error::{Error, Result};
use crate::sparql::template::Value;

/// Render one param value: the kind's own validation and escaping, then, for an
/// `iri` param, the whole-IRI rule of [`require_absolute_iri`].
///
/// # Errors
/// A value the kind rejects, or a whole-IRI value that is not absolute.
pub(crate) fn render(kind: ParamKind, template: &str, name: &str, raw: &str) -> Result<Value> {
    let rendered = kind.render(name, raw)?;
    if matches!(kind, ParamKind::Iri) {
        require_absolute_iri(template, name, raw)?;
    }
    let data = match kind {
        ParamKind::Text => raw.to_string(),
        ParamKind::Iri | ParamKind::Int => rendered.clone(),
    };
    Ok(Value {
        rendered,
        data,
        kind,
    })
}

/// Refuse a relative IRI where the template binds the param as a WHOLE IRI.
///
/// `<{name}>` with a bare `item-42` resolves to the relative IRI `<item-42>`,
/// which matches nothing: the query answers an empty, well-formed result for
/// what was a caller error. A whole-IRI param therefore needs a scheme
/// (RFC 3987 absolute IRI: `scheme ":" ...`), and a scheme that is one of the
/// template's own PREFIX names is refused as a prefixed name. A param embedded
/// inside a longer IRI (`<https://example.org/{name}>`) is a fragment and stays
/// unconstrained.
fn require_absolute_iri(template: &str, name: &str, raw: &str) -> Result<()> {
    if !template.contains(&format!("<{{{name}}}>")) {
        return Ok(());
    }
    let scheme = raw.split_once(':').map(|(scheme, _)| scheme);
    let absolute = scheme.is_some_and(|s| {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let Some(scheme) = scheme.filter(|_| absolute) else {
        return Err(Error::InvalidValue(format!(
            "param '{name}': '{raw}' is not an absolute IRI (it needs a scheme, e.g. https://...); \
             a relative IRI would match nothing"
        )));
    };
    // Prefixes are never expanded in a param value: `a:foo` is bound as the
    // IRI <a:foo>, with scheme `a`. When the template declares `PREFIX a:`, the
    // caller almost certainly meant the prefixed name, which would silently
    // match nothing, so it is refused and the caller is asked for the full IRI.
    let declared = template
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0].eq_ignore_ascii_case("PREFIX") && w[1] == format!("{scheme}:"));
    if declared {
        return Err(Error::InvalidValue(format!(
            "param '{name}': '{raw}' looks like a prefixed name ('{scheme}:' is a PREFIX of \
             this query); prefixes are not expanded in params, pass the full IRI"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::named_query::CATALOG;

    fn template(name: &str) -> &'static str {
        CATALOG.iter().find(|q| q.name == name).unwrap().template
    }

    #[test]
    fn a_compiled_in_whole_iri_param_refuses_a_bare_id() {
        let entity_facts = template("entity_facts");
        let err = render(ParamKind::Iri, entity_facts, "entity", "item-42").unwrap_err();
        assert!(
            err.to_string().contains("'item-42' is not an absolute IRI"),
            "{err}"
        );
        assert!(
            render(
                ParamKind::Iri,
                entity_facts,
                "entity",
                "urn:example:item-42"
            )
            .is_ok()
        );
    }

    #[test]
    fn non_iri_kinds_are_not_constrained() {
        assert!(render(ParamKind::Text, "<{t}>", "t", "item-42").is_ok());
    }
}
