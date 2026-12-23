//! Guarded quipu-neighborhood/v1 planning for REST and native MCP.
use crate::metrics::search_phases::neighborhood::{Phase, phase};
use crate::{EmbeddingProvider, Error, Result, SearchConfig, Store};
use serde::Deserialize;
use serde_json::Value;

#[cfg(feature = "owl")]
mod rank;
#[cfg(feature = "owl")]
mod schema;
#[cfg(test)]
mod tests;
#[cfg(feature = "owl")]
mod walk;

/// Presence, including explicit null, selects the strict parser before fallback.
pub fn requested(input: &Value) -> bool {
    input.get("neighborhood").is_some() || input.get("ontology").is_some()
}

fn invalid(reason: impl std::fmt::Display) -> Error {
    Error::InvalidValue(format!("quipu-neighborhood/v1: {reason}"))
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Walk {
    scope: String,
    seed_query: String,
    #[serde(default = "keyword")]
    seed_mode: String,
    #[serde(default = "three")]
    seed_limit: usize,
    #[serde(default = "two")]
    max_hops: usize,
    #[serde(default = "both")]
    direction: String,
    via: Vec<String>,
    #[serde(default)]
    include_seeds: bool,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(feature = "owl"), allow(dead_code))]
struct Vocabulary {
    names: Vec<String>,
    #[serde(default)]
    types: Vec<String>,
    #[serde(default = "enabled")]
    include_subclasses: bool,
    #[serde(default = "enabled")]
    include_subproperties: bool,
    #[serde(default)]
    include_inverse_properties: bool,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    graph: String,
    mode: String,
    query: String,
    neighborhood: Walk,
    ontology: Vocabulary,
    #[serde(skip_serializing)]
    embedding: Option<Vec<f32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_at: Option<String>,
    #[serde(default = "rrf")]
    fusion: String,
    #[serde(default = "half")]
    alpha: f64,
    #[serde(default = "sixty")]
    rrf_k: f64,
    #[serde(default = "ten")]
    limit: usize,
    #[serde(default)]
    #[cfg_attr(not(test), allow(dead_code))] // Retained for the scoped explanation stage.
    explain: bool,
}

fn keyword() -> String {
    "keyword".into()
}
fn both() -> String {
    "both".into()
}
fn rrf() -> String {
    "rrf".into()
}
fn three() -> usize {
    3
}
fn two() -> usize {
    2
}
fn ten() -> usize {
    10
}
fn enabled() -> bool {
    true
}
fn half() -> f64 {
    0.5
}
fn sixty() -> f64 {
    60.0
}

fn guard(config: &SearchConfig, limit: usize) -> Result<()> {
    if !config.neighborhood || !config.anchored || !config.hybrid || !config.keyword {
        return Err(invalid(
            "neighborhood, anchored, hybrid and keyword must be enabled",
        ));
    }
    if !cfg!(feature = "owl") {
        return Err(invalid("requires the owl build feature"));
    }
    if !(1..=config.max_limit.min(1000)).contains(&limit) {
        return Err(invalid("limit outside the server cap"));
    }
    config.validate_graph_exclusions().map_err(invalid)?;
    if config
        .graph_exclusion(crate::schema::ROOT_GRAPH_IRI)
        .is_some()
    {
        return Err(invalid("ROOT excluded by search configuration"));
    }
    Ok(())
}

fn parse(input: &Value) -> Result<Request> {
    if input.get("neighborhood").is_none() || input.get("ontology").is_none() {
        return Err(invalid("neighborhood and ontology are required together"));
    }
    if input
        .as_object()
        .is_some_and(|o| o.values().any(Value::is_null))
    {
        return Err(invalid("null controls are unsupported"));
    }
    // Serde also accepts positional arrays for structs. The wire format requires objects.
    if !input["neighborhood"].is_object() || !input["ontology"].is_object() {
        return Err(invalid("neighborhood and ontology must be objects"));
    }
    let mut request = Request::deserialize(input).map_err(invalid)?;
    let walk = &request.neighborhood;
    let vocab = &request.ontology;
    if request.graph != crate::schema::ROOT_GRAPH_IRI
        || request.mode != "hybrid"
        || walk.scope != "strict"
    {
        return Err(invalid("requires explicit ROOT, hybrid and strict scope"));
    }
    if request.query.trim().is_empty()
        || walk.seed_query.trim().is_empty()
        || walk.seed_mode != "keyword"
    {
        return Err(invalid("requires ranking text and a keyword seed query"));
    }
    if !(1..=10).contains(&walk.seed_limit)
        || walk.max_hops > 4
        || (walk.max_hops == 0 && !walk.include_seeds)
        || !matches!(walk.direction.as_str(), "in" | "out" | "both")
    {
        return Err(invalid("invalid seed limit, hop count or direction"));
    }
    if !(1..=16).contains(&walk.via.len())
        || vocab.types.len() > 16
        || walk
            .via
            .iter()
            .chain(&vocab.types)
            .any(|iri| oxrdf::NamedNode::new(iri).is_err())
    {
        return Err(invalid(
            "requires 1–16 predicate IRIs and at most 16 type IRIs",
        ));
    }
    if !(1..=8).contains(&vocab.names.len()) || vocab.names.iter().any(|s| s.trim().is_empty()) {
        return Err(invalid("requires 1–8 ontology names"));
    }
    if !matches!(request.fusion.as_str(), "rrf" | "weighted")
        || !(request.alpha > 0. && request.alpha < 1.)
        || !request.rrf_k.is_finite()
        || request.rrf_k < 1.
    {
        return Err(invalid("invalid fusion, alpha or rrf_k"));
    }
    if let Some(at) = &mut request.valid_at {
        *at = crate::time::normalize_rfc3339_utc(at).ok_or_else(|| invalid("invalid valid_at"))?;
    }
    Ok(request)
}

/// A validated request with its single ranking vector, ready for a local reader.
pub struct Plan {
    request: Request,
    vector: Vec<f32>,
    #[cfg(feature = "owl")]
    recipe: Option<crate::embedding_runtime::EmbeddingRecipe>,
    scope_timer: Option<crate::metrics::search_phases::neighborhood::Timer>,
}

/// Call before acquiring the server reader. Never consult a fallback provider.
pub fn prepare(
    config: &SearchConfig,
    input: &Value,
    provider: Option<&dyn EmbeddingProvider>,
) -> Result<Plan> {
    crate::time::check_request_deadline()?;
    let mut request = parse(input)?;
    guard(config, request.limit)?;
    crate::search_outcome::observation::record_neighborhood();
    let scope_timer = phase(Phase::ScopeResolution);
    #[cfg(feature = "owl")]
    let recipe = if request.embedding.is_none() {
        provider.and_then(EmbeddingProvider::recipe)
    } else {
        None
    };
    let vector = match request.embedding.take() {
        Some(v) => v,
        None => {
            let provider = provider.ok_or_else(|| invalid("no embedding provider"))?;
            provider.embed_text(&request.query)?
        }
    };
    crate::time::check_request_deadline()?;
    if vector.is_empty()
        || vector.iter().any(|x| !x.is_finite())
        || provider.is_some_and(|p| vector.len() != p.dimension())
    {
        return Err(invalid("invalid or incompatible embedding"));
    }
    Ok(Plan {
        request,
        vector,
        #[cfg(feature = "owl")]
        recipe,
        scope_timer,
    })
}

impl Plan {
    /// Rank the pinned neighborhood without global fallback.
    pub fn execute(mut self, store: &Store) -> Result<Value> {
        let timer = self.scope_timer.take();
        #[cfg(feature = "owl")]
        return self.with_snapshot(store, |store, snapshot| {
            drop(timer);
            walk::diagnostics(store, snapshot)
        });
        #[cfg(not(feature = "owl"))]
        {
            drop(timer);
            self.with_snapshot(store, |_, _| Err(invalid("requires the owl build feature")))
        }
    }

    fn with_snapshot<T>(
        &self,
        store: &Store,
        run: impl FnOnce(&Store, &Snapshot<'_>) -> Result<T>,
    ) -> Result<T> {
        crate::time::check_request_deadline()?;
        guard(store.search_config(), self.request.limit)?;
        if !store.has_sqlite_vector_backend() {
            return Err(invalid("requires local SQLite vectors"));
        }
        let _budget = crate::time::request_deadline()
            .map(|deadline| crate::sparql::ProgressGuard::install(&store.conn, deadline))
            .transpose()?;
        store.with_change_snapshot(|store| {
            let snapshot_tx = store.latest_tx_id()?;
            let valid_at = self.request.valid_at.as_deref();
            if !store.lexical_progress()?.is_some_and(|p| p.complete) {
                return Err(invalid("keyword index not ready"));
            }
            store
                .conn
                .prepare("SELECT rowid, label, graph_id FROM lexical_fts LIMIT 0")?;
            store.ensure_vector_history_at(valid_at)?;
            let bytes = i64::try_from(std::mem::size_of_val(self.vector.as_slice()))
                .map_err(|_| invalid("embedding too large"))?;
            let compatible: bool = store.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM vectors WHERE typeof(embedding)='blob' AND length(embedding)=?1 AND
                ((?2 IS NULL AND valid_to IS NULL) OR
                (valid_from <= ?2 AND (valid_to IS NULL OR valid_to > ?2))))",
                rusqlite::params![bytes, valid_at],
                |row| row.get(0),
            )?;
            if !compatible {
                return Err(invalid("no compatible embedding data"));
            }
            #[cfg(feature = "owl")]
            let versions = self.request.versions(store)?;
            #[cfg(feature = "owl")]
            let closure = self.request.expand(&versions)?;
            crate::time::check_request_deadline()?;
            run(
                store,
                &Snapshot {
                    snapshot_tx,
                    valid_at,
                    #[cfg(feature = "owl")]
                    versions: &versions,
                    #[cfg(feature = "owl")]
                    closure,
                    plan: self,
                },
            )
        })
    }
}

// Carried together to every scoped retrieval branch inside with_snapshot.
#[allow(dead_code)]
struct Snapshot<'a> {
    snapshot_tx: i64,
    valid_at: Option<&'a str>,
    #[cfg(feature = "owl")]
    versions: &'a [crate::owl::schema_closure::Version],
    #[cfg(feature = "owl")]
    closure: crate::owl::schema_closure::Closure<'a>,
    plan: &'a Plan,
}

#[cfg(any(feature = "owl", feature = "mcp"))]
/// Stable across physical restores and subsequent interval closure.
pub(crate) fn evidence_key(entry: &Value) -> String {
    use sha2::{Digest, Sha256};
    let (prefix, key) = if entry.get("ontology").is_some() {
        (
            "a",
            serde_json::json!([
                entry["ontology"],
                entry["version"],
                entry["turtle_digest"],
                entry["subject"],
                entry["predicate"],
                entry["object"]
            ]),
        )
    } else {
        (
            "f",
            serde_json::json!([
                entry["graph"],
                entry["subject"],
                entry["predicate"],
                entry["object"],
                entry["tx"]
            ]),
        )
    };
    format!("{prefix}:{:x}", Sha256::digest(key.to_string()))
}
