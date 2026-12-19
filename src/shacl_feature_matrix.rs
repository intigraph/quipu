//! Bounded admission matrix; metadata and supported expression grammar pass through.
use std::collections::BTreeSet;

use oxrdf::{Term, Triple};

use super::{RDF_TYPE, SH, key_of_subject, key_of_term};

const PREDICATES: &[&str] = &[
    "singleLine",
    "someValue",
    "memberShape",
    "minListLength",
    "maxListLength",
    "uniqueMembers",
    "rootClass",
    "uniqueValuesFor",
    "condition",
    "values",
    "shape",
    "sparqlExpr",
    "bodyExpression",
    "rule",
    "construct",
    "dataGraph",
    "shapesGraph",
    "conformsToShapesGraph",
    "entailment",
];
const CLASSES: &[&str] = &[
    "ShapeClass",
    "SPARQLConstraintComponent",
    "SelectExpression",
    "SPARQLExprExpression",
    "SPARQLFunction",
    "ListParameterExpressionFunction",
    "SPARQLTarget",
    "SPARQLTargetType",
    "SPARQLRule",
];
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

pub(super) struct Context {
    list_heads: BTreeSet<String>,
    annotated: BTreeSet<String>,
}

impl Context {
    pub(super) fn new(triples: &[Triple]) -> Self {
        let mut context = Self {
            list_heads: BTreeSet::new(),
            annotated: BTreeSet::new(),
        };
        for triple in triples {
            if [format!("{RDF}first"), format!("{RDF}rest")]
                .iter()
                .any(|iri| triple.predicate.as_str() == iri)
            {
                context.list_heads.insert(key_of_subject(&triple.subject));
            }
            #[cfg(feature = "shacl")]
            if triple.predicate.as_str() == format!("{RDF}reifies")
                && let Term::Triple(inner) = &triple.object
                && inner.predicate.as_str().starts_with(SH)
            {
                context.annotated.insert(key_of_subject(&triple.subject));
            }
        }
        context
    }

    pub(super) fn feature(&self, triple: &Triple) -> Option<String> {
        let predicate = triple.predicate.as_str();
        // Class membership requires a named RDF object, never a literal lookalike.
        let iri = if let Term::NamedNode(node) = &triple.object {
            Some(node.as_str())
        } else {
            None
        };
        if predicate == RDF_TYPE {
            return iri
                .and_then(|iri| iri.strip_prefix(SH))
                .filter(|local| CLASSES.contains(local))
                .map(|local| format!("sh:{local}"));
        }
        let local = predicate.strip_prefix(SH)?;
        if PREDICATES.contains(&local) {
            return Some(format!("sh:{local}"));
        }
        if ["severity", "message", "deactivated"].contains(&local)
            && self.annotated.contains(&key_of_subject(&triple.subject))
        {
            return Some(format!("sh:{local} constraint annotation"));
        }
        let blank = matches!(triple.object, Term::BlankNode(_));
        let list =
            iri == Some(concat!(
                "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
                "nil"
            )) || key_of_term(&triple.object).is_some_and(|key| self.list_heads.contains(&key));
        let form = match local {
            "closed" if iri == Some("http://www.w3.org/ns/shacl#ByTypes") => "ByTypes",
            "class" | "datatype" | "nodeKind" if list => "list parameter",
            "nodeKind" if iri == Some("http://www.w3.org/ns/shacl#TripleTerm") => "TripleTerm",
            "equals" | "disjoint" | "lessThan" | "lessThanOrEquals" if iri.is_none() => {
                "path parameter"
            }
            "defaultValue" if blank => "computed expression",
            _ => return None,
        };
        Some(format!("sh:{local} {form}"))
    }
}
