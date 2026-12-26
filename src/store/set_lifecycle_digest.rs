//! File-independent current-state seal shared by forward and reverse.
use crate::Result;
use crate::store::bounded_sort::SortedRows;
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
///
/// Reads one fact at a time and sorts in bounded memory.
pub(crate) fn current_state_digest(store: &Store, graph: &str) -> Result<String> {
    sorted_digest(store, graph, Some(store.routed_graph_id(graph)?))
}

/// The same digest for an exact set member, which may be absent and so empty.
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub(crate) fn declared_member_digest(store: &Store, graph: &str) -> Result<String> {
    sorted_digest(store, graph, store.declared_set_member(graph)?)
}

/// The digest of local graph `g`, or of an empty member when there is none.
pub(crate) fn sorted_digest(store: &Store, graph: &str, g: Option<i64>) -> Result<String> {
    crate::moved_graphs::refuse_archived(store, graph)?;
    let mut rows = SortedRows::new(store);
    if let Some(g) = g {
        store.each_graph_fact(GRAPH_FACTS_SQL, [g], |fact| {
            rows.push(digest_row(store, graph, &fact)?)
        })?;
    }
    let mut hash = Rows::start();
    rows.each(|row| hash.add(row))?;
    Ok(hash.finish())
}

/// The same digest over facts in memory: the reference for the streamed one.
#[cfg(test)]
pub(crate) fn digest_facts(store: &Store, graph: &str, facts: &[GraphFact]) -> Result<String> {
    let mut rows = facts
        .iter()
        .map(|fact| digest_row(store, graph, fact))
        .collect::<Result<Vec<_>>>()?;
    rows.sort_unstable();
    let mut hash = Rows::start();
    rows.iter().for_each(|row| hash.add(row));
    Ok(hash.finish())
}

pub(super) fn digest_row(store: &Store, graph: &str, row: &GraphFact) -> Result<Vec<u8>> {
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

/// The seal over length-delimited rows, added in sorted order.
pub(super) struct Rows(Sha256);

impl Rows {
    pub(super) fn start() -> Self {
        Self(Sha256::new_with_prefix(b"quipu-set-current-state/v1\0"))
    }
    pub(super) fn add(&mut self, row: &[u8]) {
        self.0.update((row.len() as u64).to_be_bytes());
        self.0.update(row);
    }
    pub(super) fn finish(self) -> String {
        hex::encode(self.0.finalize())
    }
}
