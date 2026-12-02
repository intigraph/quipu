//! Parse each registry document separately: prefixes and anonymous shapes are
//! local to that document, never to its position in a concatenated string.
use std::collections::{BTreeMap, BTreeSet};

use oxrdf::{NamedNode, NamedOrBlankNode, Term, Triple};

use crate::error::{Error, Result};

const PATH: &str = "http://www.w3.org/ns/shacl#path";

fn parse(turtle: &str) -> Result<Vec<Triple>> {
    oxrdfio::RdfParser::from_format(oxrdfio::RdfFormat::Turtle)
        .for_reader(turtle.as_bytes())
        .map(|q| {
            q.map(Triple::from)
                .map_err(|e| Error::InvalidValue(e.to_string()))
        })
        .collect()
}

/// A blank shape's structural address: its named ancestor, incoming predicates
/// and property path. Constraint values are deliberately excluded, so tightening
/// maxCount does not rename the source of an existing minCount violation.
fn address(node: &str, triples: &[Triple], visiting: &mut BTreeSet<String>) -> Result<String> {
    if !visiting.insert(node.to_owned()) {
        return Ok("cycle".into());
    }
    let mut parents = Vec::new();
    for t in triples {
        if matches!(&t.object, Term::BlankNode(b) if b.as_str() == node) {
            let parent = match &t.subject {
                NamedOrBlankNode::NamedNode(n) => n.as_str().to_owned(),
                NamedOrBlankNode::BlankNode(b) => address(b.as_str(), triples, visiting)?,
            };
            parents.push(format!("{parent}/{}", t.predicate));
        }
    }
    parents.sort();
    let mut paths: Vec<_> = triples
        .iter()
        .filter(|t| {
            matches!(&t.subject, NamedOrBlankNode::BlankNode(b) if b.as_str() == node)
                && t.predicate.as_str() == PATH
        })
        .map(|t| match &t.object {
            Term::BlankNode(b) => digest(&closure(&b.clone().into(), triples)),
            other => Ok(other.to_string()),
        })
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    visiting.remove(node);
    Ok(format!("{}[{}]", parents.join("|"), paths.join("|")))
}

/// Stable, document-scoped names for anonymous shapes. Identical structural
/// addresses are distinguished by their canonical outgoing subgraph.
pub(super) fn normalized(name: &str, turtle: &str) -> Result<String> {
    let triples = parse(turtle)?;
    let blanks: BTreeSet<_> = triples
        .iter()
        .flat_map(|t| {
            let subject = match &t.subject {
                NamedOrBlankNode::BlankNode(b) => Some(b.as_str().to_owned()),
                _ => None,
            };
            let object = match &t.object {
                Term::BlankNode(b) => Some(b.as_str().to_owned()),
                _ => None,
            };
            subject.into_iter().chain(object)
        })
        .collect();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for b in blanks {
        groups
            .entry(address(&b, &triples, &mut BTreeSet::new())?)
            .or_default()
            .push(b);
    }
    let mut names = BTreeMap::new();
    for (addr, nodes) in groups {
        for node in &nodes {
            let disambiguator = if nodes.len() > 1 {
                digest(&closure(
                    &NamedOrBlankNode::BlankNode(oxrdf::BlankNode::new_unchecked(node)),
                    &triples,
                ))?
            } else {
                String::new()
            };
            let hash = crate::share::sha256(format!("{name}|{addr}|{disambiguator}").as_bytes());
            names.insert(
                node.clone(),
                NamedNode::new_unchecked(format!("urn:quipu:plan-shape:{hash}")),
            );
        }
    }
    Ok(triples
        .into_iter()
        .map(|mut t| {
            if let NamedOrBlankNode::BlankNode(b) = &t.subject {
                t.subject = names[b.as_str()].clone().into();
            }
            if let Term::BlankNode(b) = &t.object {
                t.object = names[b.as_str()].clone().into();
            }
            format!("{t} .\n")
        })
        .collect())
}

fn closure(root: &NamedOrBlankNode, triples: &[Triple]) -> String {
    let mut todo = vec![root.clone()];
    let mut seen = BTreeSet::new();
    let mut out = String::new();
    while let Some(subject) = todo.pop() {
        if !seen.insert(subject.to_string()) {
            continue;
        }
        for t in triples.iter().filter(|t| t.subject == subject) {
            if let Term::BlankNode(b) = &t.object {
                todo.push(b.clone().into());
            }
            out.push_str(&format!("{t} .\n"));
        }
    }
    out
}

fn digest(nt: &str) -> Result<String> {
    Ok(crate::share::sha256(&crate::share::canonicalize_ntriples(
        nt.as_bytes(),
    )?))
}

/// Terms in modified existing definitions. A new definition contributes no
/// query risk merely because its domain/range names a broad existing class.
pub(super) fn changed_terms(before: &str, after: &str) -> Result<BTreeSet<String>> {
    let before = parse(before)?;
    let after = parse(after)?;
    let roots: BTreeSet<_> = before
        .iter()
        .filter_map(|t| match &t.subject {
            NamedOrBlankNode::NamedNode(n) => Some(n.as_str().to_owned()),
            _ => None,
        })
        .collect();
    let mut terms = BTreeSet::new();
    for root in roots {
        let root = NamedOrBlankNode::NamedNode(NamedNode::new_unchecked(root));
        let old = closure(&root, &before);
        let new = closure(&root, &after);
        if digest(&old)? != digest(&new)? {
            let t = super::terms(&old)?;
            terms.extend(t.classes);
            terms.extend(t.properties);
        }
    }
    Ok(terms)
}
