//! File-independent current-state seal shared by forward and reverse.
use crate::Result;
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
use crate::store::routed_reverse::GRAPH_FACTS_SQL;
use crate::store::{GraphFact, Store};
use oxrdf::{BlankNode, Literal, NamedNode};
use sha2::{Digest, Sha256};

fn subject(iri: &str) -> String {
    match iri.strip_prefix(crate::rdf::BLANK_PREFIX) {
        Some(id) => BlankNode::new_unchecked(id).to_string(),
        None => NamedNode::new_unchecked(iri).to_string(),
    }
}

/// Sorted N-Quads, with length-delimited exact native literal identity,
/// valid-from and source annotations. No local term/transaction IDs enter it.
/// Blank nodes retain their store-assigned identities; this is not RDF graph
/// isomorphism canonicalization. Multiplicity and source attribution count.
pub(crate) fn current_state_digest(store: &Store, graph: &str) -> Result<String> {
    digest_facts(store, graph, &store.export_routed_graph(graph)?)
}

/// The same digest for an exact set member, which may be absent and so empty.
/// Reads one fact at a time, so only the rows to sort stay in memory.
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub(crate) fn declared_member_digest(store: &Store, graph: &str) -> Result<String> {
    let mut rows = Vec::new();
    if let Some(g) = store.declared_set_member(graph)? {
        store.each_graph_fact(GRAPH_FACTS_SQL, [g], |fact| {
            rows.push(digest_row(store, graph, &fact)?);
            Ok(())
        })?;
    }
    Ok(digest_rows(rows))
}

pub(crate) fn digest_facts(store: &Store, graph: &str, facts: &[GraphFact]) -> Result<String> {
    let rows = facts
        .iter()
        .map(|fact| digest_row(store, graph, fact))
        .collect::<Result<_>>()?;
    Ok(digest_rows(rows))
}

fn digest_row(store: &Store, graph: &str, row: &GraphFact) -> Result<Vec<u8>> {
    let f = &row.fact;
    let object = match &f.object {
        Ok(iri) => subject(iri),
        Err(value) => match crate::rdf::value_to_term(store, value) {
            Ok(term) => term.to_string(),
            // Native byte literals have no RDF term. Give them an explicit
            // datatype and retain their exact bytes in the identity field.
            Err(_) => Literal::new_typed_literal(
                hex::encode(value.to_bytes()),
                NamedNode::new_unchecked("urn:quipu:native-value"),
            )
            .to_string(),
        },
    };
    let quad = format!(
        "{} {} {} {} .",
        subject(&f.subject),
        NamedNode::new_unchecked(&f.predicate),
        object,
        NamedNode::new_unchecked(graph)
    );
    let identity = f.object.as_ref().err().map(|v| hex::encode(v.to_bytes()));
    serde_json::to_vec(&(quad, identity, &f.valid_from, &row.source)).map_err(super::refused)
}

fn digest_rows(mut rows: Vec<Vec<u8>>) -> String {
    rows.sort_unstable();
    let mut hash = Sha256::new();
    hash.update(b"quipu-set-current-state/v1\0");
    for row in rows {
        hash.update((row.len() as u64).to_be_bytes());
        hash.update(row);
    }
    hex::encode(hash.finalize())
}
