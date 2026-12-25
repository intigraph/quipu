//! Rank fusion across graph shards; raw scores remain evidence, not cosines.
use super::*;
use crate::mcp::tools::search_fusion::exact_name;

mod pool;

struct Hit {
    row: Value,
    admitted: bool,
    rrf: f64,
    ranks: (usize, usize),
    provenance: Vec<Value>,
}

pub(super) fn responses(
    store: &Store,
    input: &Value,
    responses: Vec<(Shard, Value)>,
) -> Result<Value> {
    let _ranking =
        crate::metrics::search_phases::phase(crate::metrics::search_phases::Phase::Ranking);
    let k = input["rrf_k"]
        .as_f64()
        .unwrap_or(store.search_config().rrf_k);
    let mut hits: BTreeMap<(String, String), Hit> = BTreeMap::new();
    let mut rankings = std::collections::BTreeSet::new();
    // Only promote metadata shared by every responding shard. Per-shard
    // retrieval details remain available even when the merged modes differ.
    let common = |key: &str| {
        responses.first().and_then(|(_, first)| {
            first
                .get(key)
                .filter(|value| {
                    responses
                        .iter()
                        .all(|(_, response)| response.get(key) == Some(*value))
                })
                .cloned()
        })
    };
    let mode_reason = common("mode_reason");
    let search_mode = common("search_mode");
    let retrieval = common("retrieval").or_else(|| {
        responses
            .iter()
            .any(|(_, response)| response.get("retrieval").is_some())
            .then(|| json!({"mode":"parallel","status":"ok"}))
    });
    let lexical = !responses.is_empty()
        && responses
            .iter()
            .all(|(_, response)| response["retrieval"]["mode"] == "lexical");
    let complete = !responses.is_empty() && responses.iter().all(|(_, r)| r["complete"] == true);
    let shard_truncated = responses.iter().any(|(_, r)| r["truncated"] == true);
    let keyword_bound = responses
        .iter()
        .find_map(|(_, r)| r.get("keyword_bound").cloned());
    let pooled = responses.len() > 1;
    let shared_index = responses
        .windows(2)
        .all(|pair| pair[0].0.path == pair[1].0.path)
        && responses.iter().all(|(_, r)| r["ranking"] != "lexical");
    for (shard, response) in responses {
        rankings.insert(
            response["ranking"]
                .as_str()
                .unwrap_or("semantic")
                .to_owned(),
        );
        let rows = response["results"].as_array().cloned().unwrap_or_default();
        let min = rows
            .iter()
            .filter_map(|r| r["score"].as_f64())
            .fold(f64::INFINITY, f64::min);
        let max = rows
            .iter()
            .filter_map(|r| r["score"].as_f64())
            .fold(f64::NEG_INFINITY, f64::max);
        // A shard contributes at most once for a given full entity IRI.
        let mut seen = std::collections::BTreeSet::new();
        for (rank, mut row) in rows.into_iter().enumerate() {
            let Some(iri) = row["entity"].as_str().map(str::to_owned) else {
                continue;
            };
            if !seen.insert(iri.clone()) {
                continue;
            }
            let score = row["score"].as_f64().unwrap_or(0.0);
            let normalized = if max > min {
                (score - min) / (max - min)
            } else {
                1.0
            };
            let contribution = 1.0 / (k + (rank + 1) as f64);
            let provenance = json!({"graph":shard.graph,"store":shard.source,
                "rank":rank+1,"score":score,"normalized_score":normalized,
                "ranking":response["ranking"],"retrieval":response["retrieval"]});
            row["graph"] = json!(shard.graph);
            row["evidence_score"] = json!(score);
            let admitted = response["context_results"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["entity"] == iri))
                || (row["evidence_mode"] == "lexical"
                    && row["ranking_reason"] == "literal_substring");
            // An IRI can describe different things in different graphs. Keep
            // their text, admission and evidence in separate result identities.
            let hit = hits
                .entry((iri, shard.graph.clone()))
                .or_insert_with(|| Hit {
                    row: row.clone(),
                    admitted,
                    rrf: 0.0,
                    ranks: (0, 0),
                    provenance: Vec::new(),
                });
            if admitted && !hit.admitted {
                hit.row = row;
                hit.admitted = true;
            }
            hit.rrf += contribution;
            hit.provenance.push(provenance);
        }
    }
    let mut hits: Vec<_> = hits.into_iter().collect();
    if pooled {
        let alpha = if rankings
            .iter()
            .all(|r| matches!(r.as_str(), "keyword" | "lexical"))
        {
            0.0
        } else if rankings
            .iter()
            .all(|r| matches!(r.as_str(), "semantic" | "content"))
        {
            1.0
        } else {
            input["alpha"]
                .as_f64()
                .unwrap_or(store.search_config().alpha)
        };
        pool::fuse(&mut hits, input, k, alpha, shared_index);
    }
    // Each shard marked the rows for nodes that the query names. Keep those in
    // front of every graph's other rows, in the usual order among themselves.
    hits.sort_by(|(ai, a), (bi, b)| {
        exact_name::tier(&a.row)
            .cmp(&exact_name::tier(&b.row))
            .then_with(|| b.rrf.total_cmp(&a.rrf))
            .then_with(|| a.ranks.cmp(&b.ranks))
            .then_with(|| ai.cmp(bi))
    });
    exact_name::lift(hits.iter_mut().map(|(_, hit)| &mut hit.rrf));
    let truncated =
        shard_truncated || hits.len() > store.search_config().clamp_limit(input["limit"].as_u64());
    hits.truncate(store.search_config().clamp_limit(input["limit"].as_u64()));
    let prefixes = (input["verbose"] != true)
        .then(|| {
            let _load = crate::search_trace::phase(crate::search_trace::Phase::PrefixLoad);
            crate::compact::PrefixMap::from_store(store)
        })
        .transpose()?;
    let rows: Vec<_> = hits
        .into_iter()
        .enumerate()
        .map(|(rank, ((iri, _graph), mut hit))| {
            hit.row["entity"] = json!(prefixes.as_ref().map_or(iri.clone(), |p| p.compact(&iri)));
            hit.row["score"] = json!(hit.rrf);
            hit.row["shard_rank"] = json!(rank + 1);
            hit.row["graphs"] = json!(
                hit.provenance
                    .iter()
                    .map(|p| p["graph"].clone())
                    .collect::<Vec<_>>()
            );
            hit.row["provenance"] = json!(hit.provenance);
            hit.row
        })
        .collect();
    // Preserve the admission contract of the underlying evidence. In particular,
    // semantic-only search still requires raw cosine, never the new RRF score.
    let ranking = if rankings.iter().all(|r| r == "keyword") && !rankings.is_empty() {
        "keyword"
    } else if rankings.contains("lexical")
        && rankings.iter().all(|r| r == "lexical" || r == "keyword")
    {
        "lexical"
    } else if rankings.contains("hybrid") {
        "hybrid"
    } else {
        "semantic"
    };
    let mut response = json!({"results":rows,"count":rows.len(),"scoped":true,"ranking":ranking,
        "shard_fusion":"rrf","rrf_k":k,"normalization":"per-shard-min-max-diagnostic"});
    if ranking == "keyword" {
        response["complete"] = json!(complete && !truncated);
        response["truncated"] = json!(truncated);
    }
    if let Some(bound) = keyword_bound {
        response["keyword_bound"] = bound;
    }
    if let Some(reason) = mode_reason {
        response["mode_reason"] = reason;
    }
    if let Some(mode) = search_mode {
        response["search_mode"] = mode;
    }
    if let Some(retrieval) = retrieval {
        response["retrieval"] = retrieval;
    }
    if lexical {
        response["retrieval"] = json!({"contract":"quipu-lexical-results/v1",
            "mode":"lexical","status":"degraded","reason":"literal_matching_not_semantic"});
    }
    Ok(response)
}

#[cfg(test)]
mod pool_tests;
