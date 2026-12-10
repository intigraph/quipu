//! Strict, additive RDF term responses. Legacy renderers are deliberately separate.
use crate::{Error, Result, Store, Value, sparql::QueryResult};
use oxrdf::Term;
use serde_json::json;
use std::{collections::BTreeSet, io::Write};

mod evaluation;
pub use evaluation::evaluate;
pub(crate) use evaluation::{active, reference, reject};

/// Exact HTTP opt-in. No wildcard or substring negotiation.
pub const MEDIA_TYPE: &str = "application/vnd.quipu.rdf-terms.v2+json";
/// Advertised read capability and response contract identifier.
pub const CONTRACT: &str = "quipu.query/rdf-terms-v2";
/// Default HTTP response ceiling; authorization may impose a smaller reservation.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Select this representation only for its exact media type.
#[must_use]
pub fn accepts(accept: &str) -> bool {
    accept == MEDIA_TYPE
}

/// A bounded, named whole-response refusal. No output buffer escapes on error.
#[must_use]
pub fn refusal(reason: &str) -> Error {
    Error::InvalidValue(format!("{CONTRACT}: {reason}"))
}

/// Convert one bound cell through Quipu's validating RDF conversion.
/// Arbitrary valid datatype IRIs retain their lexical content, even when ill-typed.
pub fn cell(store: &Store, value: &Value) -> Result<serde_json::Value> {
    let reason = match value {
        Value::Ref(id) => {
            store.resolve(*id).map_err(|_| refusal("unresolved-ref"))?;
            "invalid-iri"
        }
        Value::Lang { .. } => "invalid-lang",
        Value::Typed { datatype, .. } => {
            if datatype == "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString" {
                return Err(refusal("invalid-lang"));
            }
            "invalid-datatype"
        }
        Value::Bytes(_) => return Err(refusal("bytes")),
        Value::Triple(_) => return Err(refusal("triple-term")),
        _ => "unsupported-kind",
    };
    match crate::rdf::value_to_term(store, value).map_err(|_| refusal(reason))? {
        Term::NamedNode(node) => Ok(json!({"type":"uri","value":node.as_str()})),
        Term::BlankNode(node) => Ok(json!({"type":"bnode","value":node.as_str()})),
        Term::Literal(literal) => {
            let mut cell = json!({"type":"literal","value":literal.value(),
                "datatype":literal.datatype().as_str()});
            if let Some(language) = literal.language() {
                cell["xml:lang"] = json!(language);
            }
            Ok(cell)
        }
        #[cfg(feature = "shacl")]
        Term::Triple(_) => Err(refusal("triple-term")),
    }
}

fn write_json(output: &mut impl Write, value: &impl serde::Serialize) -> Result<()> {
    serde_json::to_writer(output, value).map_err(|_| refusal("response-limit"))
}

/// Serialize SELECT/ASK without materializing another whole result tree.
/// A truncated result, malformed columns, unsupported kind, invalid term or byte
/// overflow refuses the entire response. Callers must never send partial bytes.
pub fn serialize_bounded(
    store: &Store,
    result: &QueryResult,
    truncated: bool,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if truncated {
        return Err(refusal("truncated"));
    }
    let mut output = crate::w3c::bounded_output::Output::new(max_bytes);
    match result {
        QueryResult::Ask(result) => write_json(
            &mut output,
            &json!({"contract":CONTRACT,"result_kind":"ask","result":result}),
        )?,
        QueryResult::Select { variables, rows } => {
            let names: BTreeSet<_> = variables.iter().map(String::as_str).collect();
            if names.len() != variables.len()
                || variables.iter().any(|v| oxrdf::Variable::new(v).is_err())
                || rows
                    .iter()
                    .any(|row| row.keys().any(|k| !names.contains(k.as_str())))
            {
                return Err(refusal("malformed-result"));
            }
            let put = |output: &mut crate::w3c::bounded_output::Output, bytes: &[u8]| {
                output
                    .write_all(bytes)
                    .map_err(|_| refusal("response-limit"))
            };
            put(&mut output, b"{\"contract\":")?;
            write_json(&mut output, &CONTRACT)?;
            put(&mut output, b",\"result_kind\":\"select\",\"columns\":")?;
            write_json(&mut output, variables)?;
            put(&mut output, b",\"count\":")?;
            write_json(&mut output, &rows.len())?;
            put(&mut output, b",\"rows\":[")?;
            for (index, row) in rows.iter().enumerate() {
                if index != 0 {
                    put(&mut output, b",")?;
                }
                put(&mut output, b"{")?;
                for (index, variable) in variables.iter().enumerate() {
                    if index != 0 {
                        put(&mut output, b",")?;
                    }
                    write_json(&mut output, variable)?;
                    put(&mut output, b":")?;
                    let value = row.get(variable).map(|v| cell(store, v)).transpose()?;
                    write_json(&mut output, &value)?;
                }
                put(&mut output, b"}")?;
            }
            put(&mut output, b"],\"truncated\":false}")?;
        }
        QueryResult::Graph(_) => return Err(refusal("unsupported-kind")),
    }
    Ok(output.into_bytes())
}

#[cfg(test)]
#[path = "rdf_terms_v2_tests.rs"]
mod tests;
