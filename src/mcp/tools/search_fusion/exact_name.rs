//! A query that is the exact name of a node returns that node first.
//!
//! BM25 and cosine both reward text that repeats a word, so a node whose whole
//! name is the query can rank below every document that mentions it. This step
//! runs after ranking. It finds nodes by name through existing indexes, moves
//! their rows to the front and adds the rows that ranking left out. A query
//! that names no node leaves the response untouched.
use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value as JsonValue, json};

use crate::search_graph_scope::GraphScope;
use crate::{Result, Store};
use lookup::{WHOLE, WITHOUT_TYPE, local_part};

pub(crate) mod lookup;
pub(crate) mod shared;

/// Position of a row's group in a response: whole name, name plus a type word,
/// then every other row.
pub(crate) fn tier(row: &JsonValue) -> u8 {
    match row["exact_name"].as_str() {
        Some(WHOLE) => 0,
        Some(_) => 1,
        None => 2,
    }
}

/// Whether [`place_named_first`] marked `row` as a node that the query names.
pub(crate) fn is_named(row: &JsonValue) -> bool {
    matches!(row["exact_name"].as_str(), Some(WHOLE | WITHOUT_TYPE))
}

/// Raise leading named rows to the best score below them, so that a response
/// stays in descending score order. Scores already in that order do not change.
pub(crate) fn lift<'a>(scores: impl DoubleEndedIterator<Item = &'a mut f64>) {
    let mut floor = f64::NEG_INFINITY;
    for score in scores.rev() {
        *score = score.max(floor);
        floor = *score;
    }
}

struct Placement<'a> {
    store: &'a Store,
    scope: &'a GraphScope,
    at: Option<&'a str>,
}

/// Put the nodes that `input`'s query names in front of `response`'s rows.
///
/// Only facts in the graphs this request selects are read, after configured
/// exclusions, so a name in any other graph changes nothing.
pub(crate) fn place_named_first(
    store: &Store,
    input: &JsonValue,
    response: &mut Map<String, JsonValue>,
) -> Result<()> {
    let Some(query) = input["query"].as_str() else {
        return Ok(());
    };
    // These forms ask for exactly the rows that match a stated condition.
    if ["fields", "require_complete", "sparql"]
        .iter()
        .any(|key| input.get(*key).is_some_and(|v| *v != json!(false)))
    {
        return Ok(());
    }
    let ranking = response
        .get("ranking")
        .and_then(JsonValue::as_str)
        .unwrap_or("semantic")
        .to_owned();
    let scope = GraphScope::parse_keyword(store, input)?;
    let at = input["valid_at"].as_str();
    // Pure semantic requests do not read the keyword index.
    let keyword_index =
        matches!(ranking.as_str(), "hybrid" | "keyword") && store.scoped_lexical_ready()?;
    // One IRI can have several term ids in a composed store.
    let mut named: BTreeMap<String, (&'static str, i64)> = BTreeMap::new();
    for (how, matches) in shared::find(store, query, &scope.ids, at, keyword_index)?.iter() {
        for (id, graph) in matches {
            if scope.ids.binary_search(graph).is_ok() {
                named.entry(store.resolve(*id)?).or_insert((how, *id));
            }
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    let prefixes = (input["verbose"] != true)
        .then(|| crate::compact::PrefixMap::from_store(store))
        .transpose()?;
    let display = |iri: &str| prefixes.as_ref().map_or(iri.into(), |p| p.compact(iri));
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    for iri in named.keys() {
        keys.insert(iri.clone(), iri.clone());
        keys.insert(display(iri), iri.clone());
    }

    let rows = response
        .get("results")
        .and_then(JsonValue::as_array)
        .cloned()
        .unwrap_or_default();
    let mut front = Vec::new();
    let mut rest = Vec::new();
    let mut returned = HashSet::new();
    for mut row in rows {
        match row["entity"].as_str().and_then(|entity| keys.get(entity)) {
            Some(iri) => {
                row["exact_name"] = json!(named[iri].0);
                returned.insert(iri);
                front.push(row);
            }
            None => rest.push(row),
        }
    }
    named.retain(|iri, _| !returned.contains(iri));
    let placement = Placement {
        store,
        scope: &scope,
        at,
    };
    // An added row starts from the lowest score that ranking gave.
    let lowest = front
        .iter()
        .chain(&rest)
        .filter_map(|row| row["score"].as_f64())
        .reduce(f64::min)
        .unwrap_or(1.0);
    for mut row in placement.added(input, &ranking, named, &display)? {
        if ranking != "lexical" {
            row["score"] = json!(lowest);
        }
        front.push(row);
    }
    if front.is_empty() {
        return Ok(());
    }
    front.sort_by_key(tier);
    front.extend(rest);

    let limit = store.search_config().clamp_limit(input["limit"].as_u64());
    if front.len() > limit {
        front.truncate(limit);
        if ranking == "keyword" {
            response.insert("truncated".into(), json!(true));
            response.insert("complete".into(), json!(false));
        }
    }
    let mut scores: Vec<f64> = front
        .iter()
        .map(|row| row["score"].as_f64().unwrap_or(f64::NEG_INFINITY))
        .collect();
    lift(scores.iter_mut());
    let rank = match ranking.as_str() {
        "hybrid" => Some("fusion_rank"),
        "keyword" => Some("keyword_rank"),
        _ => None,
    };
    for (index, (row, score)) in front.iter_mut().zip(scores).enumerate() {
        if row.get("score").is_some() && score.is_finite() {
            row["score"] = json!(score);
        }
        if let Some(rank) = rank {
            row[rank] = json!(index + 1);
        }
    }
    response.insert("count".into(), json!(front.len()));
    response.insert("results".into(), json!(front));
    Ok(())
}

impl Placement<'_> {
    /// Rows for named nodes that ranking did not return, nearest first.
    fn added(
        &self,
        input: &JsonValue,
        ranking: &str,
        mut named: BTreeMap<String, (&'static str, i64)>,
        display: &dyn Fn(&str) -> String,
    ) -> Result<Vec<JsonValue>> {
        let store = self.store;
        let groups: Option<Vec<&str>> = input["group_ids"]
            .as_array()
            .map(|groups| groups.iter().filter_map(JsonValue::as_str).collect());
        if !named.is_empty()
            && let Some(allowed) = super::super::search::scoped_entity_iris_at(
                store,
                input["entity_type"].as_str(),
                groups.as_deref(),
                self.at,
                ranking != "keyword" || input["infer_types"] == true,
                Some(self.scope),
            )?
        {
            named.retain(|iri, _| allowed.contains(iri));
        }
        if named.is_empty() {
            return Ok(Vec::new());
        }
        let ids: HashSet<i64> = named.values().map(|(_, id)| *id).collect();
        let mut vectors = BTreeMap::new();
        if matches!(ranking, "hybrid" | "semantic" | "content")
            && let Some(embedding) = self.query_vector(input)?
        {
            let limit = store.search_config().oversample(ids.len());
            for found in store.vector_store().vector_search_among(
                &embedding,
                limit,
                self.at,
                &ids,
                &mut |_| Ok(true),
            )? {
                // Matches arrive best first; keep each node's best text.
                vectors.entry(found.entity_id).or_insert(found);
            }
        }
        if matches!(ranking, "semantic" | "content") {
            // Pure semantic results hold only nodes that have a vector.
            named.retain(|_, (_, id)| vectors.contains_key(id));
        }
        let similarity = |id: &i64| vectors.get(id).map(|found| found.score);
        let mut order: Vec<_> = named.into_iter().collect();
        order.sort_by(|(_, (_, a)), (_, (_, b))| {
            let score = |id| similarity(id).unwrap_or(f64::NEG_INFINITY);
            score(b).total_cmp(&score(a)).then(a.cmp(b))
        });
        order
            .into_iter()
            .map(|(iri, (how, id))| {
                let graphs = self.scope.matching(store, id, self.at)?;
                let graph = graphs.first().copied().unwrap_or(0);
                let (text, from, to) = match vectors.get(&id) {
                    Some(v) => (v.text.clone(), json!(v.valid_from), json!(v.valid_to)),
                    // Text is built from current facts, which say nothing
                    // about an earlier instant.
                    None if self.at.is_some() => {
                        (local_part(&iri).to_owned(), json!(null), json!(null))
                    }
                    None => (
                        crate::embedding::build_entity_text_in_graph(store, id, graph)?,
                        json!(null),
                        json!(null),
                    ),
                };
                let graphs: Vec<_> = graphs
                    .iter()
                    .map(|g| store.graph_display_name(*g))
                    .collect();
                let mut row = json!({
                    "entity": display(&iri), "text": text, "source": "knowledge",
                    "valid_from": from, "valid_to": to, "exact_name": how,
                    "graph": graphs.first(), "graphs": graphs,
                    "plane": if graph == 0 { "ROOT" } else { "named" },
                });
                if ranking == "lexical" {
                    row["ranking_reason"] = json!("literal_substring");
                    row["evidence_mode"] = json!("lexical");
                    return Ok(row);
                }
                row["ranking_reason"] = json!(match ranking {
                    "hybrid" | "keyword" => ranking,
                    _ => "semantic",
                });
                row["similarity"] = json!(similarity(&id));
                row["bm25"] = json!(null);
                if input["explain"] == true {
                    row["explain"] = json!({"cosine": similarity(&id), "bm25": null,
                        "fused_score": null, "matched_fields": [],
                        "applied_filters": super::filters(input)});
                    row["matched_fields"] = json!([]);
                    row["snippet"] = json!(super::snippet(
                        row["text"].as_str().unwrap_or_default(),
                        input["query"].as_str().unwrap_or_default()
                    ));
                }
                Ok(row)
            })
            .collect()
    }

    fn query_vector(&self, input: &JsonValue) -> Result<Option<Vec<f32>>> {
        self.store.ensure_vector_history_at(self.at)?;
        if let Some(values) = input["embedding"].as_array() {
            return Ok(Some(
                values
                    .iter()
                    .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                    .collect(),
            ));
        }
        match input["query"].as_str() {
            Some(query) => self.store.embed_query(query),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "exact_name_tests.rs"]
mod tests;

#[cfg(test)]
mod admission_tests;
