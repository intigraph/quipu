//! Named-query observation without growing the catalog/renderer module.
use serde_json::Value as JsonValue;

/// Execute a stored or builtin named query, or list its catalog without a name.
pub fn tool_ask(store: &crate::Store, input: &JsonValue) -> crate::Result<JsonValue> {
    crate::search_outcome::observation::run(
        crate::search_outcome::Operation::NamedQuery,
        input,
        || super::ask(store, input),
    )
}

pub(super) fn json_to_param_str(v: &JsonValue) -> Option<String> {
    match v {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(super) fn rows(
    store: &crate::Store,
    name: &str,
    sparql: &str,
    result: &crate::QueryResult,
) -> JsonValue {
    use super::super::value_to_json;
    let columns: Vec<String> = result.variables().to_vec();
    let rows: Vec<JsonValue> = result
        .rows()
        .iter()
        .map(|binding| {
            let obj: serde_json::Map<String, JsonValue> = columns
                .iter()
                .filter_map(|var| {
                    binding
                        .get(var)
                        .map(|val| (var.clone(), value_to_json(store, val)))
                })
                .collect();
            JsonValue::Object(obj)
        })
        .collect();

    serde_json::json!({
        "query": name,
        "sparql": sparql,
        "columns": columns,
        "rows": rows,
        "count": rows.len(),
        "truncated": false,
    })
}
