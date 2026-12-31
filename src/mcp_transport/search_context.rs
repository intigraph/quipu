//! MCP emits admitted context only; REST retains diagnostic ranked candidates.
#[path = "search_context/neighborhood.rs"]
mod neighborhood;
use serde_json::{Value, json};

use crate::mcp::tools::search_confidence::{MIN_PROJECTED_FLOOR, projectable_floor};

/// Refuse a requested floor this projection could never admit. The server's
/// [0,1] range stays for REST diagnostics; over MCP a lower floor would only
/// ever return UNKNOWN, so it is an invalid argument instead.
pub(super) fn check_request(input: &Value) -> Result<(), String> {
    match input.get("context_similarity_floor") {
        Some(floor) if projectable_floor(floor).is_none() => Err(format!(
            "context_similarity_floor must be finite and in [{MIN_PROJECTED_FLOOR},1] over MCP; \
             lower floors are REST diagnostics only"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
fn render(text: &str) -> Result<String, &'static str> {
    render_for(text, false)
}

pub(crate) fn render_for(text: &str, strict: bool) -> Result<String, &'static str> {
    let response: Value =
        serde_json::from_str(text).map_err(|_| "UNKNOWN: invalid search context response")?;
    if strict
        && (response["neighborhood"]["contract"] != "quipu-neighborhood/v1"
            || response
                .get("ignored_fields")
                .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
            || response["retrieval"]["contract"] == "quipu-lexical-results/v1")
    {
        return Err("UNKNOWN: strict neighborhood contract unavailable");
    }
    if response["retrieval"]["contract"].as_str() == Some("quipu-lexical-results/v1") {
        return render_lexical(&response);
    }
    let context = &response["context"];
    if context["contract"].as_str() != Some("quipu-context/v1") || response.get("error").is_some() {
        return Err("UNKNOWN: search context contract unavailable");
    }
    let _floor =
        projectable_floor(&context["similarity_floor"]).ok_or("UNKNOWN: invalid context floor")?;
    let rows = match (
        response["insufficient_context"].as_bool(),
        context["outcome"].as_str(),
    ) {
        (Some(true), Some("NO CONTEXT")) => {
            let rows = response["context_results"]
                .as_array()
                .filter(|rows| rows.is_empty())
                .ok_or("UNKNOWN: invalid negative context evidence")?;
            rows.clone()
        }
        (Some(false), Some("CONTEXT")) => {
            let rows = response["context_results"]
                .as_array()
                .filter(|rows| !rows.is_empty())
                .ok_or("UNKNOWN: missing admitted context")?;
            if !rows
                .iter()
                .all(|row| crate::mcp::tools::search_confidence::valid_admitted_row(context, row))
            {
                return Err("UNKNOWN: invalid admitted similarity");
            }
            rows.clone()
        }
        _ => return Err("UNKNOWN: invalid context outcome"),
    };
    let mut view = json!({"context":context,"insufficient_context":response["insufficient_context"],
        "results":rows,"count":rows.len(),"context_results":rows});
    if strict {
        neighborhood::project(&response, &rows, &mut view)?;
    }
    for key in ["scoped", "ranking", "search_scope", "retrieval"] {
        if let Some(value) = response.get(key) {
            view[key] = value.clone();
        }
    }
    if response.get("complete").is_some() {
        let all_rows_admitted = response["results"].as_array().is_some_and(|v| v == &rows);
        view["complete"] = json!(response["complete"] == true && all_rows_admitted);
        if let Some(truncated) = response.get("truncated") {
            view["truncated"] = truncated.clone();
        }
        if response["require_complete"] == true && view["complete"] != true {
            return Err(
                "incomplete keyword context: admission omitted matches; use REST for complete diagnostic results",
            );
        }
    }
    Ok(view.to_string())
}

fn render_lexical(response: &Value) -> Result<String, &'static str> {
    let metadata = &response["retrieval"];
    // A graph that missed its deadline turns the merged status into `partial`.
    // Keep the healthy rows only while the coverage itself says so.
    let partial = response["search_scope"]["partial"] == true;
    let status = if partial { "partial" } else { "degraded" };
    if response.get("error").is_some()
        || metadata["status"] != status
        || !matches!(metadata["mode"].as_str(), Some("lexical" | "mixed"))
    {
        return Err("UNKNOWN: invalid lexical fallback status");
    }
    let rows = response["results"]
        .as_array()
        .ok_or("UNKNOWN: missing lexical rows")?;
    if response["count"].as_u64() != Some(rows.len() as u64) {
        return Err("UNKNOWN: inconsistent lexical count");
    }
    for row in rows {
        if row["evidence_mode"] == "lexical" {
            if row.get("similarity").is_some()
                || row["entity"].as_str().is_none()
                || row["text"].as_str().is_none()
            {
                return Err("UNKNOWN: invalid lexical evidence");
            }
        } else {
            let _floor = projectable_floor(&response["semantic_context"]["similarity_floor"])
                .ok_or("UNKNOWN: mixed result lacks semantic admission")?;
            if response["semantic_context"]["contract"] != "quipu-context/v1"
                || response["semantic_context"]["outcome"] != "CONTEXT"
                || !crate::mcp::tools::search_confidence::valid_admitted_row(
                    &response["semantic_context"],
                    row,
                )
            {
                return Err("UNKNOWN: mixed result violates semantic admission");
            }
        }
    }
    // Explicit lexical evidence, never a semantic CONTEXT result. Legacy
    // semantic-only consumers must retain UNKNOWN for this different contract.
    Ok(response.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ejzx_lexical_projection_requires_explicit_evidence_without_cosines() {
        let mut body = json!({"count":1,"results":[{"entity":"urn:fixture","text":"OrchidLedger","evidence_mode":"lexical"}],
            "retrieval":{"contract":"quipu-lexical-results/v1","mode":"lexical","status":"degraded"}});
        assert!(render(&body.to_string()).is_ok());
        body["results"][0]["similarity"] = json!(0.99);
        assert!(render(&body.to_string()).is_err());
        body["results"][0]
            .as_object_mut()
            .unwrap()
            .remove("similarity");
        body["retrieval"]["status"] = json!("ok");
        assert!(render(&body.to_string()).is_err());
    }

    #[test]
    fn lexical_status_must_agree_with_reported_graph_coverage() {
        for (status, partial, ok) in [
            ("degraded", json!(false), true),
            ("partial", json!(true), true),
            ("partial", json!(false), false),
            ("partial", Value::Null, false),
            ("degraded", json!(true), false),
        ] {
            let body = json!({"count":0,"results":[],"search_scope":{"partial":partial},
                "retrieval":{"contract":"quipu-lexical-results/v1","mode":"lexical","status":status}});
            assert_eq!(render(&body.to_string()).is_ok(), ok, "{status} {partial}");
        }
    }

    #[test]
    fn ejzx_mixed_projection_preserves_the_semantic_floor() {
        let mut body = json!({"count":1,"results":[{"entity":"urn:fixture","text":"OrchidLedger","similarity":0.9}],
            "semantic_context":{"contract":"quipu-context/v1","outcome":"CONTEXT","similarity_floor":0.52},
            "retrieval":{"contract":"quipu-lexical-results/v1","mode":"mixed","status":"degraded"}});
        assert!(render(&body.to_string()).is_ok());
        body["semantic_context"]["similarity_floor"] = json!(0.2);
        assert!(render(&body.to_string()).is_err());
        body["semantic_context"]["similarity_floor"] = json!(0.52);
        body["results"][0]["similarity"] = json!(0.519);
        assert!(render(&body.to_string()).is_err());
    }

    #[test]
    fn coverage_survives_context_projection_even_for_an_empty_result() {
        let body = json!({"insufficient_context":true,"context_results":[],
            "results":[{"entity":"urn:diagnostic-only"}],
            "search_scope":{"graphs":["urn:example:project"],"selection":"default"},
            "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":0.52}});
        let view: Value = serde_json::from_str(&render(&body.to_string()).unwrap()).unwrap();
        assert_eq!(view["search_scope"], body["search_scope"]);
        assert_eq!(view["results"], json!([]));
    }

    #[test]
    fn keyword_completeness_accounts_for_context_projection() {
        let mut body = json!({"ranking":"keyword","complete":true,"truncated":false,
            "insufficient_context":true,"context_results":[],
            "results":[{"entity":"urn:diagnostic-only"}],
            "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":0.52}});
        let view: Value = serde_json::from_str(&render(&body.to_string()).unwrap()).unwrap();
        assert_eq!(view["complete"], false);
        body["require_complete"] = json!(true);
        assert!(render(&body.to_string()).is_err());
        body["results"] = json!([]);
        let view: Value = serde_json::from_str(&render(&body.to_string()).unwrap()).unwrap();
        assert_eq!(view["complete"], true);
    }

    #[test]
    fn moved_graphs_survive_context_projection_without_a_truncation_claim() {
        let body = json!({"complete":false,"insufficient_context":true,"context_results":[],
            "results":[],"search_scope":{"complete":false,"moved_graphs":["urn:example:moved"]},
            "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":0.52}});
        let view: Value = serde_json::from_str(&render(&body.to_string()).unwrap()).unwrap();
        assert_eq!(view["complete"], false);
        assert_eq!(view["search_scope"], body["search_scope"]);
        assert!(view.get("truncated").is_none());
    }

    #[test]
    fn negative_outcome_requires_explicit_empty_context_rows() {
        for rows in [
            json!([{"entity":"urn:wrong","similarity":0.8}]),
            Value::Null,
            json!({}),
        ] {
            let body = json!({"insufficient_context":true,"context_results":rows,
                "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":0.52}});
            assert!(render(&body.to_string()).is_err());
        }
        let missing = json!({"insufficient_context":true,
            "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":0.52}});
        assert!(render(&missing.to_string()).is_err());
    }

    #[test]
    fn fused_context_requires_explicit_ranked_term_evidence() {
        let row = json!({"entity":"urn:holon","text":"holon definition","similarity":null,
            "ranking_reason":"hybrid","fusion_rank":1,"score":0.016});
        let mut body = json!({"ranking":"hybrid","insufficient_context":false,"context_results":[row],
            "context":{"contract":"quipu-context/v1","outcome":"CONTEXT","similarity_floor":0.52,
                "admission":"hybrid-ranked-terms/v1","fusion_rank_limit":20,
                "query_terms":["holon","definition"],"required_identifiers":[]}});
        assert!(render(&body.to_string()).is_ok());
        body["context_results"][0]["text"] = json!("unrelated");
        body["context_results"][0]["entity"] = json!("urn:unrelated");
        assert!(render(&body.to_string()).is_err());
        body["context_results"][0] = row;
        body["context"].as_object_mut().unwrap().remove("admission");
        assert!(render(&body.to_string()).is_err());
    }

    #[test]
    fn negative_outcome_requires_supported_floor() {
        for floor in [
            json!(0.2),
            Value::Null,
            json!(true),
            json!(1.1),
            json!(0.52),
        ] {
            let body = json!({"insufficient_context":true,"context_results":[],
                "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":floor}});
            assert_eq!(render(&body.to_string()).is_ok(), floor == json!(0.52));
        }
    }

    const BELOW: f64 = MIN_PROJECTED_FLOOR - 1e-4;

    #[test]
    fn request_floor_matches_projection_at_both_boundaries() {
        for (floor, ok) in [
            (json!(MIN_PROJECTED_FLOOR), true),
            (json!(1.0), true),
            (json!(BELOW), false),
            (json!(0.0), false),
            (json!(1.0001), false),
            (json!("0.52"), false),
            (Value::Null, false),
        ] {
            let input = json!({"query":"q","context_similarity_floor":floor});
            assert_eq!(check_request(&input).is_ok(), ok, "{floor}");
            let body = json!({"insufficient_context":true,"context_results":[],
                "context":{"contract":"quipu-context/v1","outcome":"NO CONTEXT","similarity_floor":floor}});
            assert_eq!(render(&body.to_string()).is_ok(), ok, "{floor}");
        }
        assert!(check_request(&json!({"query":"q"})).is_ok());
    }

    #[test]
    fn advertised_schema_floor_is_the_projected_floor() {
        let search = crate::tool_definitions()
            .into_iter()
            .find(|d| d["name"] == "quipu_search")
            .unwrap();
        let floor = &search["inputSchema"]["properties"]["context_similarity_floor"];
        assert_eq!(floor["minimum"], json!(MIN_PROJECTED_FLOOR));
        assert_eq!(floor["maximum"], json!(1));
        assert_eq!(floor["default"], json!(MIN_PROJECTED_FLOOR));
    }

    #[test]
    fn keyword_context_keeps_the_floor_boundary_without_comparing_bm25() {
        let row = json!({"entity":"urn:holon","text":"holon definition","similarity":null,
            "ranking_reason":"keyword","keyword_rank":1,"score":7.5});
        for (floor, ok) in [(MIN_PROJECTED_FLOOR, true), (1.0, true), (BELOW, false)] {
            let body = json!({"ranking":"keyword","insufficient_context":false,"context_results":[row],
                "context":{"contract":"quipu-context/v1","outcome":"CONTEXT","similarity_floor":floor,
                    "admission":"keyword-ranked-terms/v1","fusion_rank_limit":20,
                    "query_terms":["holon","definition"],"required_identifiers":[]}});
            assert_eq!(render(&body.to_string()).is_ok(), ok, "{floor}");
        }
    }

    #[test]
    fn lexical_and_mixed_rows_keep_explicit_unknown_at_the_boundaries() {
        let lexical = json!({"count":1,"results":[{"entity":"urn:fixture","text":"OrchidLedger","evidence_mode":"lexical"}],
            "retrieval":{"contract":"quipu-lexical-results/v1","mode":"lexical","status":"degraded"}});
        assert!(render(&lexical.to_string()).is_ok());
        for (floor, similarity, ok) in [
            (MIN_PROJECTED_FLOOR, MIN_PROJECTED_FLOOR, true),
            (1.0, 1.0, true),
            (BELOW, 0.9, false),
            (MIN_PROJECTED_FLOOR, BELOW, false),
        ] {
            let body = json!({"count":1,"results":[{"entity":"urn:fixture","text":"OrchidLedger","similarity":similarity}],
                "semantic_context":{"contract":"quipu-context/v1","outcome":"CONTEXT","similarity_floor":floor},
                "retrieval":{"contract":"quipu-lexical-results/v1","mode":"mixed","status":"degraded"}});
            assert_eq!(
                render(&body.to_string()).is_ok(),
                ok,
                "{floor} {similarity}"
            );
        }
    }

    #[test]
    fn paraphrases_survive_projection_only_with_semantic_evidence() {
        use crate::mcp::tools::search_confidence::Policy;
        let input = json!({"query":"automobile repairs","context_similarity_floor":0.8});
        let policy = Policy::parse(&input).unwrap();
        for (mode, parallel) in [
            ("semantic", false),
            ("semantic", true),
            ("hybrid", false),
            ("hybrid", true),
            ("keyword", false),
            ("keyword", true),
        ] {
            let mut row = json!({"entity":"urn:garage","text":"fixing cars","ranking_reason":mode,
            "similarity":0.8,"score":0.99});
            if mode == "hybrid" {
                row = crate::mcp::tools::search_fusion::fuse(
                &[json!({"entity":"urn:garage","text":"fixing cars","similarity":0.8,"score":0.8})],
                &[],
                (0.5, "rrf", 60.),
                1,
                &input,
                false,
            )
            .pop()
            .unwrap();
            } else if mode == "keyword" {
                row["keyword_rank"] = json!(1);
            }
            if parallel {
                row["shard_rank"] = json!(1);
                row["evidence_score"] = json!(0.95);
            }
            let mut body = json!({"ranking":mode,"results":[row]});
            if parallel {
                body["shard_fusion"] = json!("rrf");
            }
            policy.annotate(&input, &mut body).unwrap();
            let view: Value = serde_json::from_str(&render(&body.to_string()).unwrap()).unwrap();
            assert_eq!(view["context"]["top_term_coverage"], 0.0);
            if mode == "keyword" {
                assert_eq!(view["results"], json!([]));
                continue;
            }
            assert_eq!(view["results"], json!([row]), "{body}");
            let mut wrong_id = body.clone();
            wrong_id["context"]["required_identifiers"] = json!(["garage-42"]);
            assert!(render(&wrong_id.to_string()).is_err());
            for bad in [Value::Null, json!(0.79), json!(1.1), json!("0.9")] {
                let mut forged = body.clone();
                forged["context_results"][0]["similarity"] = bad.clone();
                assert!(render(&forged.to_string()).is_err());
                forged["results"][0]["similarity"] = bad;
                policy.annotate(&input, &mut forged).unwrap();
                assert_eq!(forged["context"]["outcome"], "NO CONTEXT");
                assert!(!render(&forged.to_string()).unwrap().contains("garage"));
            }
        }
    }
}
