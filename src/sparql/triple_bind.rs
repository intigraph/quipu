//! Shared SQL and resident-model triple binding and compatibility.
use super::pattern_util::bind_var;
use super::{Bindings, triple_alias::Dictionary};
use crate::types::Value;
use crate::{Result, Store};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern};

/// Canonical terms for one matched SQL or resident-model triple.
pub(super) struct MatchedRow {
    pub(super) e_id: i64,
    pub(super) a_id: i64,
    pub(super) v: Value,
    pub(super) g_id: Option<i64>,
}

pub(super) fn bind_row(
    store: &Store,
    tp: &TriplePattern,
    bindings: &Bindings,
    row: MatchedRow,
    bind_graph_var: Option<&str>,
) -> Result<Option<Bindings>> {
    bind_row_inner(
        store,
        tp,
        bindings,
        row,
        bind_graph_var,
        false,
        &mut Dictionary::default(),
    )
}

/// Share compatibility checks between SQL and the resident model. Only a
/// subject verified in the primary dictionary can skip normal resolution.
pub(super) fn bind_row_inner(
    store: &Store,
    tp: &TriplePattern,
    bindings: &Bindings,
    row: MatchedRow,
    bind_graph_var: Option<&str>,
    verified_subject: bool,
    dictionary: &mut Dictionary,
) -> Result<Option<Bindings>> {
    let e_id = row.e_id;
    let mut new_bindings = bindings.clone();
    let mut compatible = true;

    // Bind subject variable (or blank node used as join variable).
    match &tp.subject {
        TermPattern::Variable(var) => {
            // A blank-node subject binds as the SAME kind of value the object
            // position gives it (a Ref), so `?x :p ?y . ?y a :c` joins when ?y
            // is a blank node. It used to bind as Value::Str("_:y") here while
            // the object binding was Value::Ref, so the two never compared
            // equal and every such join silently dropped its blank-node rows
            // (W3C entailment `owlds02`, aegis-56bvs2). Hidden until now
            // because the root-default `rdf:type <C>` path binds Ref itself.
            // The id is known: bind the local id for its IRI, or this id when the
            // term exists only in an attached layer. Never a string: that made a
            // layer-only subject's binding depend on the term cache (aegis-gwu).
            let e_val = if verified_subject
                || (super::count_stream::direct_refs() && !store.has_attachments())
            {
                Value::Ref(e_id)
            } else {
                dictionary.reference(store, e_id)?
            };
            if !bind_var(&mut new_bindings, var.as_str(), e_val, &mut compatible) {
                return Ok(None);
            }
        }
        TermPattern::BlankNode(b) => {
            let e_val = if verified_subject {
                Value::Ref(e_id)
            } else {
                let e_iri = store.resolve(e_id)?;
                Value::Ref(store.lookup(&e_iri)?.unwrap_or(e_id))
            };
            if !bind_var(&mut new_bindings, b.as_str(), e_val, &mut compatible) {
                return Ok(None);
            }
        }
        _ => {}
    }

    let MatchedRow { a_id, v, g_id, .. } = row;
    // Bind predicate variable.
    if let NamedNodePattern::Variable(var) = &tp.predicate {
        let a_val = if super::count_stream::direct_refs() && !store.has_attachments() {
            Value::Ref(a_id)
        } else {
            dictionary.reference(store, a_id)?
        };
        if !bind_var(&mut new_bindings, var.as_str(), a_val, &mut compatible) {
            return Ok(None);
        }
    }

    // Bind object variable (or blank node used as join variable).
    match &tp.object {
        TermPattern::Variable(var) => {
            if !bind_var(&mut new_bindings, var.as_str(), v, &mut compatible) {
                return Ok(None);
            }
        }
        TermPattern::BlankNode(b)
            if !bind_var(&mut new_bindings, b.as_str(), v, &mut compatible) =>
        {
            return Ok(None);
        }
        _ => {}
    }

    // Bind the graph variable for `GRAPH ?g { … }` (quipu #36): ?g resolves
    // to the graph's IRI (g is the interned id of that IRI). Same ?g across
    // a BGP is enforced by the join in eval_bgp via bind_var compatibility.
    if let (Some(g_var), Some(gid)) = (bind_graph_var, g_id) {
        // g is the interned term id of the graph IRI (schema.rs), and this
        // branch only runs for named graphs (g<>0), so gid is always a
        // valid term id — bind ?g to it directly as a ref.
        if !bind_var(&mut new_bindings, g_var, Value::Ref(gid), &mut compatible) {
            return Ok(None);
        }
    }

    Ok(if compatible { Some(new_bindings) } else { None })
}
