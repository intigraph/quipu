//! File-independent current-state digest shared by forward and reverse.
use super::*;
use oxrdf::{BlankNode, NamedNode, NamedOrBlankNode, Quad, Term};

fn node(iri: &str) -> Result<NamedOrBlankNode> {
    if let Some(id) = iri.strip_prefix("_:") {
        BlankNode::new(id)
            .map(Into::into)
            .map_err(|e| Error::InvalidValue(e.to_string()))
    } else {
        NamedNode::new(iri)
            .map(Into::into)
            .map_err(|e| Error::InvalidValue(e.to_string()))
    }
}

/// SHA-256 of sorted canonical N-Quads, each paired with its exact valid-from
/// in a JSON tuple (unambiguous escaping/lengths). Current facts have no
/// valid-to. Duplicates count; dictionary IDs, transaction IDs and physical
/// layout do not. Blank node labels retain identity, rather than being relabeled.
/// Non-RDF raw byte values refuse instead of silently losing identity.
pub fn current_state_digest(store: &Store, graph: &str) -> Result<String> {
    let graph_node = NamedNode::new(graph).map_err(|e| Error::InvalidValue(e.to_string()))?;
    let mut lines = Vec::new();
    for row in store.export_routed_graph(graph)? {
        let object = match &row.fact.object {
            Ok(iri) => match node(iri)? {
                NamedOrBlankNode::NamedNode(n) => Term::NamedNode(n),
                NamedOrBlankNode::BlankNode(n) => Term::BlankNode(n),
            },
            Err(value) => crate::rdf::value_to_term(store, value)?,
        };
        let predicate =
            NamedNode::new(&row.fact.predicate).map_err(|e| Error::InvalidValue(e.to_string()))?;
        let quad = Quad::new(
            node(&row.fact.subject)?,
            predicate,
            object,
            graph_node.clone(),
        );
        lines.push(
            serde_json::to_string(&(format!("{quad} ."), row.fact.valid_from))
                .map_err(|e| Error::InvalidValue(e.to_string()))?,
        );
    }
    lines.sort();
    let mut hash = Sha256::new();
    hash.update(b"quipu-current-nquads-v1\n");
    for line in lines {
        hash.update(line);
        hash.update(b"\n");
    }
    Ok(hex::encode(hash.finalize()))
}
