//! Independent SQLite graph readers, with bounded fan-out and honest coverage.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::search_graph_scope::GraphScope;
use crate::{Error, Result, Store};

mod merge;
mod single;
#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    static SCORED: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
    static INDEPENDENT_SCANS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

type Reader = Arc<Mutex<Option<Store>>>;
pub(crate) type Readers = BTreeMap<(String, String), Reader>;

#[derive(Clone)]
struct Shard {
    graph: String,
    source: String,
    path: String,
}

/// None preserves specialized/in-memory/delegated execution contracts.
pub(crate) fn run(
    store: &Store,
    input: &Value,
    search: fn(&Store, &Value) -> Result<Value>,
) -> Result<Option<Value>> {
    let config = store.search_config();
    if !config.parallel
        || !store.has_sqlite_vector_backend()
        || ["anchor", "structured_query", "filters"]
            .iter()
            .any(|key| input.get(*key).is_some())
        || store.conn.path().is_none_or(str::is_empty)
    {
        return Ok(None);
    }
    let scope = GraphScope::parse_keyword(store, input)?;
    validate(config, input)?;
    let mode = input["mode"].as_str().unwrap_or(&config.mode);
    let semantic = mode == "semantic"
        || (mode == "hybrid" && input["alpha"].as_f64().unwrap_or(config.alpha) > 0.0)
        || (mode == "auto" && (input.get("embedding").is_some() || store.has_embedding_provider()));
    if semantic {
        GraphScope::parse(store, input)?;
    }
    if input["ranking"] == "content" && scope.ids.as_slice() != [0] {
        return Err(Error::InvalidValue(
            "content ranking currently supports ROOT only".into(),
        ));
    }
    let shards = shards(store, &scope)?;
    crate::search_outcome::observation::record_planned_shards(shards.len());
    if shards.len() == 1 {
        return single::run(store, input, search, &scope, &shards[0]);
    }
    let remaining = crate::time::request_deadline().map(|d| d.remaining_millis());
    let ms = shard_budget(config.shard_timeout_ms, remaining);
    let deadline = crate::time::Deadline::after_millis(ms);
    let mut request = input.clone();
    let automatic = config.mode == "auto"
        && input.get("mode").is_none()
        && input.get("query").is_some()
        && (input.get("embedding").is_none() || input[crate::SERVER_DERIVED_EMBEDDING] == true);
    embed_once(store, &mut request)?;
    // Full IRIs are the identity contract between independently interned files.
    request["verbose"] = json!(true);
    // Each shard must rank exactly the candidates a single-graph request sees.
    // The backend already oversamples internally. Enlarging its result limit
    // here oversamples twice, changing hybrid fusion and multiplying work.
    let (tx, rx) = mpsc::channel();
    let mut pending = BTreeMap::new();
    let mut coverage = Vec::new();
    let traces: BTreeMap<_, _> = shards
        .iter()
        .map(|s| {
            (
                (s.source.clone(), s.graph.clone()),
                crate::search_trace::shard::Trace::new(input),
            )
        })
        .collect();
    let mut readers = store.search_readers.borrow_mut();
    // Do not retain idle connections to graphs no longer selected/registered.
    readers.retain(|key, reader| {
        Arc::strong_count(reader) > 1
            || shards
                .iter()
                .any(|s| key == &(s.path.clone(), s.graph.clone()))
    });
    // Only sibling readers of the same file can reuse a broad ranking.
    // A lone reader of an attached file can skip the snapshot index walk.
    let mut rankings = BTreeMap::<&str, Option<Arc<crate::vector::RequestRanking>>>::new();
    if semantic {
        for shard in &shards {
            rankings
                .entry(&shard.path)
                .and_modify(|slot| {
                    slot.get_or_insert_with(Arc::default);
                })
                .or_default();
        }
    }
    for (index, shard) in shards.iter().enumerate() {
        if deadline.passed() {
            coverage.push(status(shard, "timeout", None));
            continue;
        }
        let key = (shard.path.clone(), shard.graph.clone());
        if !readers.contains_key(&key) && readers.len() >= config.max_search_shards {
            coverage.push(status(shard, "capacity", None));
            continue;
        }
        let reader = readers.entry(key).or_default();
        // A timed-out worker retains its reader. Never enqueue work behind it.
        if Arc::strong_count(reader) > 1 {
            coverage.push(status(shard, "busy", None));
            continue;
        }
        let reader = reader.clone();
        let ranking = rankings.get(shard.path.as_str()).and_then(Clone::clone);
        #[cfg(test)]
        let scored = SCORED.with(Arc::clone);
        #[cfg(test)]
        let independent = INDEPENDENT_SCANS.get();
        let shard = shard.clone();
        let mut request = request.clone();
        let object = request.as_object_mut().expect("validated object");
        object.remove("graphs");
        object.remove("all_graphs");
        object.insert("graph".into(), json!(shard.graph));
        let tx = tx.clone();
        let config = config.clone();
        let base = store.base_ns.clone();
        let namespaces = store.namespace_settings.clone();
        let owl = store.owl_config.clone();
        let labels = store.labels_config.clone();
        let embedding = store.embedding_config.clone();
        let provider = store.embedding_provider.clone();
        let trace = traces[&(shard.source.clone(), shard.graph.clone())].clone();
        // Each worker owns one connection. No shared &Store crosses threads.
        let spawned = std::thread::Builder::new()
            .name("quipu-search-shard".into())
            .spawn(move || {
                let _budget = crate::time::set_request_deadline(Some(deadline));
                let out: Result<Value> = trace.run(|| {
                    crate::time::check_request_deadline()?;
                    let mut guard = reader
                        .lock()
                        .map_err(|_| Error::Store("search reader panicked".into()))?;
                    if guard.is_none() {
                        *guard = Some(Store::open_read_only(&shard.path)?);
                    }
                    let reader = guard.as_mut().unwrap();
                    reader.request_ranking = ranking.as_ref().map_or_else(std::sync::Weak::new, Arc::downgrade);
                    #[cfg(test)]
                    if independent {
                        reader.request_ranking = Default::default();
                    }
                    reader.search_config = config;
                    reader.search_config.parallel = false;
                    reader.base_ns = base;
                    reader.namespace_settings = namespaces;
                    reader.owl_config = owl;
                    reader.labels_config = labels;
                    reader.embedding_config = embedding;
                    reader.embedding_provider = provider;
                    reader.set_busy_timeout(Duration::from_millis(deadline.remaining_millis()))?;
                    crate::time::check_request_deadline()?;
                    let snapshot = reader.conn.unchecked_transaction()?;
                    let as_of_tx = reader.latest_tx_id()?;
                    if automatic {
                        prepare_automatic(reader, &mut request)?;
                    }
                    let mut result = search(reader, &request)?;
                    // Automatic hybrid selection adds an explicit mode, which
                    // bypasses the single-reader backend metadata wrapper.
                    if automatic
                        && request[crate::SERVER_DERIVED_EMBEDDING] == true
                        && result.get("retrieval").is_none()
                    {
                        let backends = crate::mcp::tools::fresh_search::backend_state(reader)?;
                        result["retrieval"] = json!({
                            "mode": result["ranking"], "embedding_source":"server",
                            "status": if backends.get("notice").is_some() { "degraded" } else { "ok" },
                            "backends":backends,
                        });
                    }
                    result["search_scope"]["as_of_tx"] = json!(as_of_tx);
                    snapshot.rollback()?;
                    crate::time::check_request_deadline()?;
                    Ok(result)
                });
                #[cfg(test)]
                scored.fetch_add(crate::vector::members::ROWS_SCORED.get(), std::sync::atomic::Ordering::Relaxed);
                drop(reader);
                let _ = tx.send((index, out));
            });
        match spawned {
            Ok(_) => {
                pending.insert(index, shards[index].clone());
            }
            Err(error) => coverage.push(status(
                &shards[index],
                "unavailable",
                Some(error.to_string()),
            )),
        }
    }
    drop(readers);
    drop(tx);
    let mut responses = BTreeMap::new();
    let mut validation_error = None;
    while !pending.is_empty() {
        match rx.recv_timeout(Duration::from_millis(deadline.remaining_millis())) {
            Ok((index, result)) => {
                let shard = pending.remove(&index).expect("one result per worker");
                match result {
                    Ok(response) => {
                        let mut complete = status(&shard, "complete", None);
                        complete["retrieval"] = response["retrieval"].clone();
                        complete["as_of_tx"] = response["search_scope"]["as_of_tx"].clone();
                        coverage.push(complete);
                        responses.insert(index, (shard, response));
                    }
                    Err(error @ Error::InvalidValue(_))
                        if !store.graph_stores.iter().any(|s| s.alias == shard.source) =>
                    {
                        validation_error = Some(error);
                    }
                    Err(error) => {
                        let state = if deadline.passed() {
                            "timeout"
                        } else {
                            "error"
                        };
                        coverage.push(status(&shard, state, Some(error.to_string())));
                    }
                }
            }
            Err(_) => break,
        }
    }
    if let Some(error) = validation_error {
        return Err(error);
    }
    coverage.extend(pending.values().map(|s| status(s, "timeout", None)));
    for entry in &mut coverage {
        traces[&(
            entry["store"].as_str().expect("shard store").to_owned(),
            entry["graph"].as_str().expect("shard graph").to_owned(),
        )]
            .annotate(entry);
    }
    coverage.sort_by(|a, b| a["graph"].as_str().cmp(&b["graph"].as_str()));
    if responses.is_empty() && !coverage.is_empty() {
        // No completed search means no evidence of absence. Surface a failure
        // rather than merging missing answers into a successful empty result.
        return Err(deadline.request_timeout());
    }
    let partial = coverage.iter().any(|s| s["status"] != "complete");
    let mut response = merge::responses(store, input, responses.into_values().collect())?;
    response["search_scope"] = scope.coverage(store, input);
    response["search_scope"]["execution"] = json!("parallel-graphs/v1");
    response["search_scope"]["shards"] = json!(coverage);
    response["search_scope"]["partial"] = json!(partial);
    response["search_scope"]["shard_timeout_ms"] = json!(ms);
    if partial {
        if response["ranking"] == "keyword" {
            response["complete"] = json!(false);
        }
        if response.get("retrieval").is_none() {
            response["retrieval"] = json!({"mode":"parallel"});
        }
        response["retrieval"]["status"] = json!("partial");
    }
    Ok(Some(response))
}

fn status(shard: &Shard, state: &str, error: Option<String>) -> Value {
    json!({"graph":shard.graph,"store":shard.source,"status":state,"error":error.map(Value::String)})
}

fn shards(store: &Store, scope: &GraphScope) -> Result<Vec<Shard>> {
    scope
        .ids
        .iter()
        .map(|id| {
            let source: Option<String> = if *id == 0 {
                None
            } else {
                store
                    .conn
                    .query_row("SELECT source FROM main.graphs WHERE g=?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .flatten()
            };
            let path = if let Some(alias) = &source {
                store
                    .attachments()
                    .iter()
                    .find(|a| &a.alias == alias)
                    .ok_or_else(|| Error::Store("search graph source is not attached".into()))?
                    .path
                    .clone()
            } else {
                store.conn.path().unwrap().to_owned()
            };
            Ok(Shard {
                graph: store.graph_display_name(*id),
                source: source.unwrap_or_else(|| "main".into()),
                path,
            })
        })
        .collect()
}

fn embed_once(store: &Store, input: &mut Value) -> Result<()> {
    let config = store.search_config();
    let mode = input["mode"].as_str().unwrap_or(&config.mode);
    let alpha = input["alpha"].as_f64().unwrap_or(config.alpha);
    if input.get("embedding").is_none()
        && mode != "keyword"
        && !(mode == "hybrid" && alpha == 0.0)
        && let Some(query) = input["query"].as_str()
        && let Some(embedding) = store.embed_query(query)?
    {
        input["embedding"] = json!(embedding);
        input[crate::SERVER_DERIVED_EMBEDDING] = json!(true);
    }
    Ok(())
}

fn prepare_automatic(reader: &Store, input: &mut Value) -> Result<()> {
    let config = reader.search_config();
    // Leave text-only automatic requests implicit so the single-shard path
    // retains its fallback reason, lexical contract and readiness checks.
    let keyword_ready = config.keyword && reader.lexical_progress()?.is_some_and(|p| p.complete);
    if keyword_ready && config.hybrid && input.get("embedding").is_some() {
        input["mode"] = json!("hybrid");
    } else if input[crate::SERVER_DERIVED_EMBEDDING] == true
        && reader.vector_store().vector_count()? == 0
    {
        // A graph with no vectors must retain its bounded lexical fallback.
        input.as_object_mut().unwrap().remove("embedding");
        input
            .as_object_mut()
            .unwrap()
            .remove(crate::SERVER_DERIVED_EMBEDDING);
    }
    Ok(())
}

fn validate(config: &crate::SearchConfig, input: &Value) -> Result<()> {
    if !input.is_object() || (input.get("query").is_none() && input.get("embedding").is_none()) {
        return Err(Error::InvalidValue(
            "search requires query text or embedding".into(),
        ));
    }
    if !(1..=64).contains(&config.max_search_shards) {
        return Err(Error::InvalidValue(
            "max_search_shards must be in 1..64".into(),
        ));
    }
    if input
        .get("mode")
        .is_some_and(|v| !matches!(v.as_str(), Some("semantic" | "keyword" | "hybrid")))
    {
        return Err(Error::InvalidValue(
            "mode must be semantic, keyword, or hybrid".into(),
        ));
    }
    if input
        .get("ranking")
        .is_some_and(|v| !matches!(v.as_str(), Some("content" | "semantic")))
    {
        return Err(Error::InvalidValue(
            "ranking must be content or semantic".into(),
        ));
    }
    if input
        .get("fusion")
        .is_some_and(|v| !matches!(v.as_str(), Some("weighted" | "rrf")))
    {
        return Err(Error::InvalidValue("fusion must be weighted or rrf".into()));
    }
    if input.get("explain").is_some_and(|v| !v.is_boolean()) {
        return Err(Error::InvalidValue("explain must be boolean".into()));
    }
    let mode = input["mode"].as_str().unwrap_or(&config.mode);
    if mode == "hybrid" && (!config.hybrid || input.get("infer_types").is_some_and(|v| v != true)) {
        return Err(Error::InvalidValue(
            "hybrid requires enabled fusion and infer_types=true".into(),
        ));
    }
    if mode == "keyword" && !config.keyword {
        return Err(Error::InvalidValue("keyword search is disabled".into()));
    }
    if mode == "keyword"
        || (mode == "hybrid" && input["alpha"].as_f64().unwrap_or(config.alpha) != 1.0)
    {
        let query = input["query"].as_str().ok_or_else(|| {
            Error::InvalidValue("keyword and hybrid search require query text".into())
        })?;
        crate::lexical::match_expression(query)?;
    }
    for (name, default, valid) in [("alpha", config.alpha, 0), ("rrf_k", config.rrf_k, 1)] {
        let n = input.get(name).map_or(Some(default), Value::as_f64);
        if n.is_none_or(|n| {
            !n.is_finite()
                || if valid == 0 {
                    !(0.0..=1.0).contains(&n)
                } else {
                    n <= 0.0
                }
        }) {
            return Err(Error::InvalidValue(format!("invalid {name}")));
        }
    }
    Ok(())
}

fn shard_budget(configured: u64, remaining: Option<u64>) -> u64 {
    let automatic = remaining.map_or(30_000, |ms| ms.saturating_mul(4) / 5);
    let budget = if configured == 0 {
        automatic
    } else {
        configured
    };
    remaining.map_or(budget, |ms| ms.min(budget))
}
