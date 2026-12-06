//! Execute expressions with the pinned SHACL engine, independently of expected results.
use oxrdf::{NamedNode, Term};
use rudof_rdf::rdf_core::{NeighsRDF, RDFFormat};
use rudof_rdf::rdf_impl::{OxigraphInMemory, ReaderMode};
use serde_json::{Value, json};
use shacl_engine::ir::{IRNodeExpr, IRSchema};
use shacl_engine::rdf::ShaclParser;
use shacl_engine::validator::{RecursionSemantics, engine::NativeEngine};
use std::collections::HashMap;

const SHT: &str = "http://www.w3.org/ns/shacl-test#";

pub(super) fn evaluate(text: &str, base: &str, entry: &str) -> Result<Value, String> {
    run(text, base, entry).map_err(|e| e.to_string())
}

fn run(text: &str, base: &str, entry: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let graph = OxigraphInMemory::from_reader(
        &mut std::io::Cursor::new(text),
        "fixture",
        &RDFFormat::Turtle,
        Some(base),
        &ReaderMode::Lax,
    )?;
    let entry: Term = NamedNode::new(entry)?.into();
    let one = |subject: &Term, predicate: &str| -> Result<Term, Box<dyn std::error::Error>> {
        let values = graph.objects_for(subject, &NamedNode::new(predicate)?.into())?;
        if values.len() != 1 {
            return Err(format!("expected one {predicate}").into());
        }
        Ok(values.into_iter().next().unwrap())
    };
    let action = one(
        &entry,
        "http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#action",
    )?;
    let expression = one(&action, &format!("{SHT}nodeExpr"))?;
    let focus = graph
        .objects_for(&action, &NamedNode::new(format!("{SHT}focusNode"))?.into())?
        .into_iter()
        .next()
        .unwrap_or_else(|| NamedNode::new_unchecked("urn:quipu:no-focus-node").into());
    let mut scope = HashMap::new();
    // Scope variable names are predicates on the action, not guessed from expression text.
    use rudof_rdf::rdf_core::{Any, term::Triple};
    let subject: oxrdf::NamedOrBlankNode = action.clone().try_into()?;
    for triple in graph.triples_matching(&subject, &Any, &Any)? {
        if let Some(name) = triple.pred().as_str().strip_prefix(&format!("{SHT}scope-")) {
            scope.insert(name.to_string(), triple.obj().clone());
        }
    }
    let mut parser = ShaclParser::new(graph.clone());
    let ast = parser.parse()?;
    let expression = parser.parse_node_expr(&expression)?;
    let mut schema = IRSchema::compile(&ast)?;
    let expression = IRNodeExpr::compile(&expression, &ast, &mut schema)?;
    let mut engine = NativeEngine::new(RecursionSemantics::default());
    let nodes = expression.evaluate(&graph, &focus, &scope, &mut engine, &schema)?;
    Ok(json!({"nodes": nodes.iter().map(super::rdf::term).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_nodes_instead_of_echoing_expected_result() {
        let text = r#"
            @prefix sht: <http://www.w3.org/ns/shacl-test#> .
            @prefix mf: <http://www.w3.org/2001/sw/DataAccess/tests/test-manifest#> .
            @prefix shnex: <http://www.w3.org/ns/shacl-node-expr#> .
            <urn:test> mf:action [ sht:nodeExpr [ shnex:count (4 3 3) ] ] ;
                mf:result (999) .
        "#;
        let result = evaluate(text, "https://example.org/test", "urn:test").unwrap();
        assert_eq!(result["nodes"][0]["value"], "3");
        assert_eq!(
            result["nodes"][0]["datatype"],
            "http://www.w3.org/2001/XMLSchema#integer"
        );
    }

    #[test]
    fn missing_action_is_an_error() {
        assert!(evaluate("", "https://example.org/test", "urn:test").is_err());
    }
}
