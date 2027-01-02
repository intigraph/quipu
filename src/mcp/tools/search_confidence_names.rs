//! Name evidence: the query is the exact name of a node, so that node's row is
//! usable although its vector is far from the query.
//!
//! The name stands in for the cosine floor only. It gives the row no score, and
//! it says nothing about any other row.
use serde_json::{Value, json};

use super::{PARALLEL_RULE, Policy, Subject, projectable_floor};
use crate::mcp::tools::search_fusion::exact_name;

const RULE: &str = "exact-name/v1";
/// Below every cosine, so that each other check still decides.
const WAIVED: Policy = Policy { floor: -1.0 };

/// Whether `row` is a semantic row for a node that the query names and passes
/// every admission check except the floor.
pub(super) fn admits(
    row: &Value,
    terms: &[String],
    identifiers: &[String],
    rule: Option<&str>,
    subject: Subject,
) -> bool {
    matches!(rule, None | Some(PARALLEL_RULE))
        && exact_name::is_named(row)
        && row["evidence_mode"] != "lexical"
        && matches!(
            row["ranking_reason"].as_str(),
            None | Some("semantic" | "contentless_artifact")
        )
        && !terms.is_empty()
        && WAIVED
            .evaluate_with(row, terms, identifiers, rule, subject)
            .reason
            == "sufficient_context"
}

/// Say in the response context that `count` rows are there by name only.
pub(super) fn declare(context: &mut Value, count: usize, terms: &[String]) {
    if count > 0 {
        context["name_evidence"] = json!({"rule": RULE, "admitted_count": count});
        context["query_terms"] = json!(terms);
    }
}

/// Consumer side of [`admits`]: the context must declare the rule.
pub(super) fn valid(context: &Value, row: &Value) -> bool {
    let strings = |key: &str| -> Option<Vec<String>> {
        serde_json::from_value(context.get(key)?.clone()).ok()
    };
    let rule = match context.get("admission") {
        None => None,
        Some(rule) if rule == PARALLEL_RULE => Some(PARALLEL_RULE),
        Some(_) => return false,
    };
    context["name_evidence"]["rule"] == RULE
        && projectable_floor(&context["similarity_floor"]).is_some()
        && strings("query_terms")
            .zip(strings("required_identifiers"))
            .is_some_and(|(terms, ids)| admits(row, &terms, &ids, rule, Subject::FirstTerm))
}
