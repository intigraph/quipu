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
use crate::{Result, Store, Value};

/// Words that say what kind of thing is wanted, not what it is called.
const TYPE_WORDS: [&str; 4] = ["host", "service", "server", "repository"];
const LABELS: [&str; 2] = [
    "http://www.w3.org/2000/01/rdf-schema#label",
    "http://www.w3.org/2004/02/skos/core#prefLabel",
];
const MAX_NAME_BYTES: usize = 512;
/// Index entries read per probe. Names are looked up, never searched for.
const PROBE_LIMIT: usize = 1024;

const WHOLE: &str = "query";
const WITHOUT_TYPE: &str = "query_without_type_word";

/// Position of a row's group in a response: whole name, name plus a type word,
/// then every other row.
pub(crate) fn tier(row: &JsonValue) -> u8 {
    match row["exact_name"].as_str() {
        Some(WHOLE) => 0,
        Some(_) => 1,
        None => 2,
    }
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

/// The names a query can stand for: all of it, or all but one type word.
fn names(query: &str) -> Vec<(String, &'static str)> {
    if query.len() > MAX_NAME_BYTES {
        return Vec::new();
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    let is_type = |word: &str| TYPE_WORDS.iter().any(|t| t.eq_ignore_ascii_case(word));
    let mut out = Vec::new();
    if let [first, rest @ ..] = words.as_slice() {
        out.push((words.join(" "), WHOLE));
        if let [middle @ .., last] = rest {
            if is_type(last) {
                let name = std::iter::once(first).chain(middle).copied();
                out.push((name.collect::<Vec<_>>().join(" "), WITHOUT_TYPE));
            }
            if is_type(first) {
                out.push((rest.join(" "), WITHOUT_TYPE));
            }
        }
    }
    out
}

fn fold(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Spellings that an exact, case-sensitive index seek can answer.
fn spellings(name: &str) -> Vec<String> {
    let lower = name.to_lowercase();
    let mut chars = lower.chars();
    let capital = chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect());
    let mut out = vec![name.to_owned(), name.to_uppercase(), capital, lower];
    out.sort();
    out.dedup();
    out
}

fn local_part(iri: &str) -> &str {
    iri.rsplit(['/', '#', ':']).next().unwrap_or(iri)
}

/// Fact visibility: `?2` holds the graph ids, `?3` the instant if there is one.
/// Current visibility stays literal so SQLite can use its partial indexes.
fn visible(at: Option<&str>) -> &'static str {
    if at.is_some() {
        "op=1 AND +g IN (SELECT value FROM json_each(?2)) AND valid_from<=?3 AND (valid_to IS NULL OR valid_to>?3)"
    } else {
        "op=1 AND +g IN (SELECT value FROM json_each(?2)) AND valid_to IS NULL AND ?3 IS NULL"
    }
}

struct Lookup<'a> {
    store: &'a Store,
    scope: &'a GraphScope,
    graphs: String,
    at: Option<&'a str>,
    keyword_index: bool,
}

impl Lookup<'_> {
    /// Nodes in scope whose label or last IRI part is `name`.
    fn find(&self, name: &str) -> Result<HashSet<i64>> {
        crate::time::check_request_deadline()?;
        let mut ids = HashSet::new();
        let spellings = spellings(name);
        for predicate in LABELS {
            for attribute in self.store.lookup_all(predicate)? {
                for spelling in &spellings {
                    let value = Value::Str(spelling.clone()).to_bytes();
                    self.labelled(attribute, &value, &mut ids)?;
                }
            }
        }
        let iri_part = !name.contains([' ', '/', '#', ':']);
        if iri_part {
            for spelling in &spellings {
                let iri = format!("{}{spelling}", self.store.base_ns());
                for id in self.store.lookup_all(&iri)? {
                    if self.scope.contains(self.store, id, self.at)? {
                        ids.insert(id);
                    }
                }
            }
        }
        if self.keyword_index && name.chars().any(char::is_alphanumeric) {
            let wanted = fold(name);
            self.indexed("label", "label", name, &mut ids, |v| fold(v) == wanted)?;
            if iri_part {
                // The index holds the last part twice (as written, then split
                // into words), so the doubled phrase passes over longer names.
                // The single phrase finds a camel-case name in another case.
                for phrase in [crate::lexical::local_tokens(name), name.to_owned()] {
                    self.indexed("iri_tokens", "entity_iri", &phrase, &mut ids, |v| {
                        local_part(v).to_lowercase() == wanted
                    })?;
                }
            }
        }
        Ok(ids)
    }

    /// Seek each distinct subject of one label value. Repeated claims of the
    /// same label do not add work.
    fn labelled(&self, attribute: i64, value: &[u8], ids: &mut HashSet<i64>) -> Result<()> {
        let conn = &self.store.conn;
        let mut next = conn.prepare_cached(
            "SELECT e FROM facts WHERE v=?1 AND a=?2 AND e>?3 ORDER BY e LIMIT 1",
        )?;
        let mut live = conn.prepare_cached(&format!(
            "SELECT 1 FROM facts WHERE e=?1 AND a=?4 AND v=?5 AND {} LIMIT 1",
            visible(self.at)
        ))?;
        let mut after = i64::MIN;
        for _ in 0..PROBE_LIMIT {
            use rusqlite::OptionalExtension;
            let Some(entity) = next
                .query_row(rusqlite::params![value, attribute, after], |r| r.get(0))
                .optional()?
            else {
                break;
            };
            after = entity;
            if live.exists(rusqlite::params![
                entity,
                self.graphs,
                self.at,
                attribute,
                value
            ])? {
                ids.insert(entity);
            }
        }
        Ok(())
    }

    /// Read keyword index entries whose `column` starts with `phrase`, keep
    /// those whose stored `field` is the whole name, and check their facts.
    fn indexed(
        &self,
        column: &str,
        field: &str,
        phrase: &str,
        ids: &mut HashSet<i64>,
        is_name: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let conn = &self.store.conn;
        // Current entity documents have negative row ids. They describe the
        // present, so a historical request reads assertions only.
        let rows = if self.at.is_some() { "AND rowid>0" } else { "" };
        let mut entries = conn.prepare_cached(&format!(
            "SELECT rowid,{field} FROM lexical_fts WHERE lexical_fts MATCH ?1 {rows} LIMIT ?2"
        ))?;
        let expression = format!("{{{column}}} : ^\"{}\"", phrase.replace('"', "\"\""));
        let entries = entries
            .query_map(rusqlite::params![expression, PROBE_LIMIT as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut fact = conn.prepare_cached(&format!(
            "SELECT e FROM facts WHERE rowid=?1 AND {}",
            visible(self.at)
        ))?;
        for (row, value) in entries {
            if !value.is_some_and(|value| is_name(&value)) {
                continue;
            }
            let mut found = fact.query(rusqlite::params![row.abs(), self.graphs, self.at])?;
            if let Some(found) = found.next()? {
                ids.insert(found.get(0)?);
            }
        }
        Ok(())
    }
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
    let lookup = Lookup {
        store,
        graphs: json!(scope.ids).to_string(),
        at: input["valid_at"].as_str(),
        // Pure semantic requests do not read the keyword index.
        keyword_index: matches!(ranking.as_str(), "hybrid" | "keyword")
            && store.scoped_lexical_ready()?,
        scope: &scope,
    };
    // One IRI can have several term ids in a composed store.
    let mut named: BTreeMap<String, (&'static str, i64)> = BTreeMap::new();
    for (name, how) in names(query) {
        for id in lookup.find(&name)? {
            named.entry(store.resolve(id)?).or_insert((how, id));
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
    // An added row starts from the lowest score that ranking gave.
    let lowest = front
        .iter()
        .chain(&rest)
        .filter_map(|row| row["score"].as_f64())
        .reduce(f64::min)
        .unwrap_or(1.0);
    for mut row in lookup.added(input, &ranking, named, &display)? {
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

impl Lookup<'_> {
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
