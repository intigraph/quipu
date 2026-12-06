//! Field-selected keyword results and explicit completeness contracts.
use super::search::scoped_entity_iris_at;
use crate::metrics::search_phases::{Phase, phase};
use crate::{Error, Result, Store};
use serde_json::Value as JsonValue;

fn fields(input: &JsonValue) -> Result<Option<Vec<String>>> {
    let Some(value) = input.get("fields") else {
        return Ok(None);
    };
    let values = value
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::InvalidValue("fields must be a nonempty array".into()))?;
    values
        .iter()
        .map(|v| match v.as_str() {
            Some("title") | Some("label") => Ok("title".into()),
            Some("description") => Ok("description".into()),
            _ => Err(Error::InvalidValue("unknown keyword field".into())),
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

pub(super) fn validate(input: &JsonValue) -> Result<()> {
    fields(input)?;
    if input
        .get("require_complete")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(Error::InvalidValue(
            "require_complete must be boolean".into(),
        ));
    }
    if (input.get("fields").is_some() || input.get("require_complete").is_some())
        && (input["mode"] != "keyword"
            || ["anchor", "structured_query", "filters"]
                .iter()
                .any(|k| input.get(*k).is_some()))
    {
        return Err(Error::InvalidValue(
            "fields and require_complete require plain mode=keyword".into(),
        ));
    }
    Ok(())
}

pub(super) fn finish(input: &JsonValue, mut response: JsonValue) -> Result<JsonValue> {
    if response["ranking"] == "keyword" {
        let complete = response["complete"] == true && response["search_scope"]["partial"] != true;
        response["complete"] = complete.into();
    }
    if input["require_complete"] == true && response["complete"] != true {
        return Err(Error::InvalidValue(
            "keyword results are incomplete; increase limit or narrow scope".into(),
        ));
    }
    if input["require_complete"] == true {
        response["require_complete"] = true.into();
    }
    Ok(response)
}

pub(super) fn keyword_response(store: &Store, input: &JsonValue) -> Result<JsonValue> {
    keyword_response_in(store, input, None)
}

pub(super) fn keyword_response_in(
    store: &Store,
    input: &JsonValue,
    candidates: Option<&std::collections::HashSet<i64>>,
) -> Result<JsonValue> {
    let graph_scope = crate::search_graph_scope::GraphScope::parse_keyword(store, input)?;
    if !store.search_config().keyword {
        return Err(Error::InvalidValue(
            "keyword search is disabled ([quipu.search] keyword = false)".into(),
        ));
    }
    let infer_types = match input.get("infer_types") {
        None => false,
        Some(JsonValue::Bool(value)) => *value,
        Some(_) => return Err(Error::InvalidValue("infer_types must be boolean".into())),
    };
    if input.get("anchor").is_some()
        || input.get("embedding").is_some()
        || input
            .get("ranking")
            .and_then(JsonValue::as_str)
            .is_some_and(|r| r != "semantic")
    {
        return Err(Error::InvalidValue(
            "keyword mode does not accept embedding, anchor, or content ranking".into(),
        ));
    }
    let query = input
        .get("query")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| Error::InvalidValue("keyword mode requires query text".into()))?;
    let limit = store
        .search_config()
        .clamp_limit(input.get("limit").and_then(JsonValue::as_u64));
    let valid_at = input.get("valid_at").and_then(JsonValue::as_str);
    let groups: Option<Vec<&str>> = input
        .get("group_ids")
        .and_then(JsonValue::as_array)
        .map(|v| v.iter().filter_map(JsonValue::as_str).collect());
    let scope = scoped_entity_iris_at(
        store,
        input.get("entity_type").and_then(JsonValue::as_str),
        groups.as_deref(),
        valid_at,
        infer_types,
        Some(&graph_scope),
    )?;
    let scope = if let Some(ids) = candidates {
        let neighbours = ids
            .iter()
            .map(|id| store.resolve(*id))
            .collect::<Result<std::collections::HashSet<_>>>()?;
        Some(scope.map_or(neighbours.clone(), |allowed| {
            allowed.intersection(&neighbours).cloned().collect()
        }))
    } else {
        scope
    };
    let keyword_timer = phase(Phase::Keyword);
    let fields = fields(input)?;
    let mut matches = store.keyword_search_request(
        (query, fields.as_deref()),
        limit.saturating_add(1),
        valid_at,
        scope.as_ref(),
        &graph_scope.ids,
    )?;
    let truncated = matches.len() > limit;
    matches.truncate(limit);
    drop(keyword_timer);
    let _hydration = phase(Phase::Hydration);
    let prefixes = if input
        .get("verbose")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
    {
        None
    } else {
        Some(crate::compact::PrefixMap::from_store(store)?)
    };
    let results: Vec<_> = matches
        .into_iter()
        .enumerate()
        .map(|(index, hit)| {
            let m = hit.matched;
            let iri = store.resolve(m.entity_id)?;
            let mut result = serde_json::json!({
                "entity": prefixes.as_ref().map_or(iri.clone(), |p| p.compact(&iri)),
                "text": m.text, "score": m.score, "bm25": -m.score,
                "ranking_reason": "keyword", "keyword_rank": index + 1, "source": "knowledge",
                "valid_from": m.valid_from, "valid_to": m.valid_to,
                "language": hit.language, "datatype":hit.datatype, "type_iri":hit.type_iri,
                "plane": if hit.graph_id == 0 { "ROOT" } else { "named" }
            });
            if input
                .get("explain")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false)
            {
                result["matched_fields"] = serde_json::json!(hit.matched_fields);
                result["snippet"] =
                    serde_json::json!(super::search_fusion::lexical_snippet(&hit.snippet));
            }
            if graph_scope.explicit {
                result["graph"] = serde_json::json!(store.graph_display_name(hit.graph_id));
                result["graphs"] =
                    serde_json::json!(graph_scope.names(store, m.entity_id, valid_at)?);
            }
            Ok(result)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(
        serde_json::json!({"complete":!truncated,"truncated":truncated,"count":results.len(),"results":results,"scoped":scope.is_some() || graph_scope.explicit,"ranking":"keyword","indexed_types":"asserted","infer_types":infer_types}),
    )
}
