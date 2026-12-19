//! Graph IRIs on every result row and hit.
//!
//! A query row carries a parallel `row_graphs` entry: the graphs that row may
//! derive from. With one admitted graph the entry is exact. With several, it
//! is the whole admitted dataset, a conservative superset that policy and
//! freshness checks can rely on, and `graph_provenance` says `dataset`. The
//! row bindings themselves are untouched, so no variable name can collide.
use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::LocalResponse;

/// Annotate a query body with the graphs every row, triple or answer read.
pub(crate) fn annotate_query(body: &mut Value, selected: &BTreeSet<String>) {
    let graphs: Vec<&str> = selected.iter().map(String::as_str).collect();
    let tier = if graphs.len() == 1 {
        "exact"
    } else {
        "dataset"
    };
    for key in ["rows", "triples"] {
        if let Some(n) = body.get(key).and_then(Value::as_array).map(Vec::len) {
            body["row_graphs"] = json!(vec![&graphs; n]);
        }
    }
    body["graphs"] = json!(graphs);
    body["graph_provenance"] = json!(tier);
}

/// Require a graph IRI on every search hit. The search scope is always
/// explicit, so a hit names its graph; a single-graph selection fills a
/// missing one, and anything else is refused rather than released unlabelled.
pub(crate) fn require_hit_graphs(
    mut response: LocalResponse,
    selected: &[String],
) -> LocalResponse {
    if response.status != 200 {
        return response;
    }
    let Some(hits) = response
        .body
        .get_mut("results")
        .and_then(Value::as_array_mut)
    else {
        return response;
    };
    for hit in hits {
        if hit.get("graph").and_then(Value::as_str).is_some() {
            continue;
        }
        let [graph] = selected else {
            return LocalResponse::refuse(
                503,
                "provenance_unknown",
                "a search hit could not be attributed to one graph",
            );
        };
        hit["graph"] = json!(graph);
        hit["graphs"] = json!([graph]);
    }
    response
}
