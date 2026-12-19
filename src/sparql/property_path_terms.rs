//! Term resolution and result bindings for property paths.
use super::*;

pub(super) fn resolve_term_to_id(
    store: &Store,
    term: &TermPattern,
    bindings: &Bindings,
) -> Result<Option<i64>> {
    match term {
        // A composed store can hold an IRI only in an attached file; the
        // local-only lookup would leave such an endpoint unfixed.
        // `lookup_all` returns the canonical id first.
        TermPattern::NamedNode(n) if store.has_attachments() => {
            Ok(store.lookup_all(n.as_str())?.into_iter().next())
        }
        TermPattern::NamedNode(n) => Ok(store.lookup(n.as_str())?),
        TermPattern::BlankNode(b) => match bindings.get(b.as_str()) {
            Some(Value::Ref(id)) => Ok(Some(*id)),
            _ => Ok(None),
        },
        TermPattern::Variable(v) => match bindings.get(v.as_str()) {
            Some(Value::Ref(id)) => Ok(Some(*id)),
            _ => Ok(None),
        },
        TermPattern::Literal(_) => Ok(None),
        #[cfg(feature = "shacl")]
        TermPattern::Triple(_) => Ok(None),
    }
}

pub(super) fn id_to_value(store: &Store, id: i64) -> Result<Value> {
    let iri = store.resolve(id)?;
    if iri.starts_with("_:") {
        Ok(Value::Str(iri))
    } else {
        // Local id when the IRI has one, else this attached-layer id.
        Ok(Value::Ref(store.lookup(&iri)?.unwrap_or(id)))
    }
}

pub(super) fn push_unique(vec: &mut Vec<(i64, i64)>, pair: (i64, i64)) {
    if !vec.contains(&pair) {
        vec.push(pair);
    }
}

/// Get variable names from subject/object `TermPattern`s in a path pattern.
pub fn path_pattern_vars(subject: &TermPattern, object: &TermPattern) -> Vec<String> {
    let mut vars = Vec::new();
    match subject {
        TermPattern::Variable(v) => vars.push(v.as_str().to_string()),
        TermPattern::BlankNode(b) => vars.push(b.as_str().to_string()),
        _ => {}
    }
    match object {
        TermPattern::Variable(v) => vars.push(v.as_str().to_string()),
        TermPattern::BlankNode(b) => vars.push(b.as_str().to_string()),
        _ => {}
    }
    vars
}
