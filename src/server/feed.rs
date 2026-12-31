//! Read-only change feeds use WAL readers; consumer commits keep the writer.

use super::{
    SharedStore,
    base::{AppError, blocking},
};
use axum::{
    extract::{Query, State},
    http::HeaderMap,
};
use serde_json::{Value as JsonValue, json};

/// Dropped before the store guard, including early errors and abandoned HTTP calls.
struct StoreTiming {
    client: String,
    endpoint: &'static str,
    wait: std::time::Duration,
    acquired: std::time::Instant,
}

impl StoreTiming {
    fn acquired(client: String, endpoint: &'static str, wait: std::time::Duration) -> Self {
        Self {
            client,
            endpoint,
            wait,
            acquired: std::time::Instant::now(),
        }
    }
}

impl Drop for StoreTiming {
    fn drop(&mut self) {
        quipu::metrics::metrics().observe_store_time(
            &self.client,
            self.endpoint,
            self.wait.as_secs_f64(),
            self.acquired.elapsed().as_secs_f64(),
        );
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct TransactionParams {
    since: Option<i64>,
    limit: Option<i64>,
    cursor: Option<String>,
    qualified: Option<bool>,
}

/// Query parameters for the event-log pull API (event-log P1).
#[derive(serde::Deserialize)]
pub(crate) struct EventParams {
    /// Return events with offset STRICTLY AFTER this. Explicit `since` wins
    /// over `consumer` so a caller can inspect any window without moving (or
    /// consulting) its durable cursor.
    since: Option<i64>,
    limit: Option<i64>,
    /// Comma-separated event types (e.g. `edge.added,type.new`).
    types: Option<String>,
    /// Filter to a single `group_id` (episode grouping, e.g. `aegis-ontology`).
    group: Option<String>,
    /// One registered named graph's events; absent means ROOT's, as before
    /// graphs could emit. Combines with `types` and `group` by AND.
    graph: Option<String>,
    /// Resume from this consumer's durable committed offset.
    consumer: Option<String>,
}

/// Query parameters for the change feed (quipu-2ae).
#[derive(serde::Deserialize)]
pub(crate) struct ChangeParams {
    /// Serve transactions STRICTLY AFTER this id (default 0 = from genesis).
    since: Option<i64>,
    /// Max transactions per page (whole transactions only).
    limit: Option<i64>,
    /// `new_values` (default) | `old_and_new_values` | `new_row`.
    capture: Option<String>,
    /// Graph IRI to scope to; absent spans all graphs.
    graph: Option<String>,
    /// Comma-separated predicate IRIs; only their records (aegis-n0wc.3).
    predicate: Option<String>,
    /// Comma-separated subject IRIs; only their records (aegis-n0wc.3).
    subject: Option<String>,
    /// One `<predicate> <term>` membership condition: only records whose
    /// subject satisfies it before or after their transaction (aegis-n0wc.3).
    member: Option<String>,
}

/// Most IRIs in one `predicate` or `subject` list (aegis-n0wc.3).
pub(crate) const MAX_TERM_LIST: usize = 64;

/// Split a comma-separated IRI list: no empty member, at most
/// [`MAX_TERM_LIST`]. `None` when the list is malformed.
pub(crate) fn term_list(list: &str) -> Option<Vec<&str>> {
    let items: Vec<&str> = list.split(',').map(str::trim).collect();
    (items.len() <= MAX_TERM_LIST && items.iter().all(|i| !i.is_empty())).then_some(items)
}

/// Term ids for a comma-separated IRI list. An IRI the store has never seen
/// matches nothing, so it is dropped (an all-unknown list matches nothing,
/// which `Some(empty)` says).
fn term_ids(
    store: &quipu::Store,
    list: Option<&str>,
    what: &str,
) -> quipu::Result<Option<Vec<i64>>> {
    let Some(list) = list else {
        return Ok(None);
    };
    let items = term_list(list).ok_or_else(|| {
        quipu::Error::InvalidValue(format!(
            "{what} must be 1 to {MAX_TERM_LIST} comma-separated IRIs"
        ))
    })?;
    let mut ids = Vec::new();
    for iri in items {
        if let Some(id) = store.lookup(iri)? {
            ids.push(id);
        }
    }
    Ok(Some(ids))
}

/// GET /changes — pull fact-level change records in commit order.
///
/// The page's `next_tx` is the cursor for the next call; `watermark_tx` /
/// `watermark_timestamp` distinguish an idle store from a broken feed. Per
/// entity, records arrive in commit order; across entities there is no
/// ordering promise. See `store::changes` for the full contract.
pub(crate) async fn changes_get(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(p): Query<ChangeParams>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let mut page = changes_get_with_cursor(State(store.clone()), headers, Query(p), None).await?;
    crate::protection::local_changes(&store, &mut page.0);
    Ok(page)
}

/// Catch-up may scan from a proven floor, but boundaries validate the original
/// delivered cursor as well. This argument is internal, never a query option.
pub(crate) async fn changes_get_with_cursor(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(p): Query<ChangeParams>,
    delivered: Option<i64>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let split = store.local_catalog.get().is_some();
    let client = super::query_usage::client(&headers);
    blocking(move || {
        // READ POOL, not the writer (aegis-4cfnck). Every call below is a
        // SELECT; on the writer mutex each poll of the feed serialised against
        // every write in the store, and a reactor polling it is the heaviest
        // steady reader it has.
        let waiting = std::time::Instant::now();
        let store = store.read();
        let _timing = StoreTiming::acquired(client, "/changes", waiting.elapsed());
        let capture = match p.capture.as_deref() {
            None => quipu::store::changes::Capture::NewValues,
            Some(name) => quipu::store::changes::Capture::parse(name).ok_or_else(|| {
                quipu::Error::InvalidValue(format!(
                    "capture must be new_values, old_and_new_values, or new_row; got {name:?}"
                ))
            })?,
        };
        let graph =
            match p.graph.as_deref() {
                None => None,
                Some("ROOT" | quipu::schema::ROOT_GRAPH_IRI) if split => Some(0),
                Some(iri) => Some(store.lookup(iri)?.ok_or_else(|| {
                    quipu::Error::InvalidValue(format!("unknown graph IRI: {iri}"))
                })?),
            };
        let scope = quipu::store::changes::TermScope {
            attributes: term_ids(&store, p.predicate.as_deref(), "predicate")?,
            entities: term_ids(&store, p.subject.as_deref(), "subject")?,
        };
        let limit = usize::try_from(p.limit.unwrap_or(100).clamp(1, 10_000)).unwrap_or(100);
        let since = p.since.unwrap_or(0);
        let member = match p.member.as_deref() {
            None => None,
            Some(text) => {
                let spec = quipu::store::changes::member::MemberSpec::parse(text)?;
                Some(store.member_condition(&spec)?)
            }
        };
        let page = store.with_change_snapshot(|store| {
            if let Some(delivered) = delivered {
                store.check_member_migration_boundary(
                    delivered,
                    since,
                    graph.as_ref().map(std::slice::from_ref),
                )?;
            }
            let page = match member {
                None => store.changes_after_scoped(since, limit, capture, graph, &scope)?,
                Some(Some(member)) => {
                    store.changes_after_member(since, limit, capture, graph, &scope, &member)?
                }
                // A predicate or IRI value the store has never seen: no subject
                // satisfies the condition, so nothing matches.
                Some(None) => {
                    let nothing = quipu::store::changes::TermScope {
                        attributes: Some(Vec::new()),
                        entities: None,
                    };
                    store.changes_after_scoped(since, limit, capture, graph, &nothing)?
                }
            };
            Ok(page)
        })?;
        Ok(axum::Json(page.to_json()))
    })
    .await
}

/// GET /events — pull a batch of ROOT's graph-change events in offset order.
/// Response: `{events, next_offset, lag, pruned_through, history_lost,
/// committed_offset?}`; pass `next_offset` back as `since` (or POST
/// /events/commit it) to page forward. `history_lost` is true when retention
/// deleted an event of a requested type after `since`, or deleted history
/// this store cannot account for (see `store::events_history`); a gap the
/// type filter skipped never sets it.
///
/// A named graph's events are read at `/events/graph`, never here: a server
/// that predates named-graph events ignores an unknown `graph` parameter and
/// would answer with ROOT's events, while it answers an unknown route 404.
/// So `graph` is refused here, and a client never learns to depend on it.
pub(crate) async fn events_get(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(p): Query<EventParams>,
) -> Result<axum::Json<JsonValue>, AppError> {
    if p.graph.is_some() {
        return Err(quipu::Error::InvalidValue(
            "/events serves ROOT's events; read a named graph's at /events/graph".into(),
        )
        .into());
    }
    events_batch(store, headers, p, None).await
}

/// GET /events/graph?graph=<IRI> — one registered committed named graph's
/// events, its own log and offsets. Same parameters and response as `/events`.
pub(crate) async fn events_graph_get(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(mut p): Query<EventParams>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let Some(graph) = p.graph.take() else {
        return Err(quipu::Error::InvalidValue("/events/graph requires graph".into()).into());
    };
    if store.local_catalog.get().is_some()
        && matches!(graph.as_str(), "ROOT" | quipu::schema::ROOT_GRAPH_IRI)
    {
        return events_batch(store, headers, p, None).await;
    }
    events_batch(store, headers, p, Some(graph)).await
}

async fn events_batch(
    store: SharedStore,
    headers: HeaderMap,
    p: EventParams,
    graph: Option<String>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let split = store.local_catalog.get().is_some();
    let client = super::query_usage::client(&headers);
    blocking(move || {
        // READ POOL (aegis-4cfnck). events_after and latest_event_offset are
        // two statements on a pooled reader, so a write committing between
        // them can make `lag` read slightly HIGH for one poll. `next_offset`,
        // the cursor, is unaffected, and lag is a gauge, not an ordering promise.
        let waiting = std::time::Instant::now();
        let store = store.read();
        let _timing = StoreTiming::acquired(client, "/events", waiting.elapsed());
        let committed: Option<i64> = match (&p.since, &p.consumer) {
            (None, Some(c)) => Some(store.consumer_committed_in(c, graph.as_deref())?),
            _ => None,
        };
        let since = p.since.unwrap_or_else(|| committed.unwrap_or(0));
        let limit = usize::try_from(p.limit.unwrap_or(100).clamp(1, 10_000)).unwrap_or(100);
        let types: Option<Vec<String>> = p.types.as_deref().map(|t| {
            t.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        });
        if let Some(iri) = graph.as_deref()
            && store.committed_graph_id(iri)?.is_none()
        {
            return Err(quipu::Error::InvalidValue(format!(
                "not a registered committed named graph: {iri}"
            ))
            .into());
        }
        let rows = store.events_after_in(
            since,
            limit,
            types.as_deref(),
            p.group.as_deref(),
            graph.as_deref(),
        )?;
        // next_offset is the cursor for the NEXT call; when the batch is empty
        // it stays at `since` so polling is a fixpoint, not a rewind.
        let next_offset = rows.last().map_or(since, |r| r.offset);
        // Lag counts ALL events of the reader's graph scope beyond the cursor,
        // unfiltered by type or group — "how far behind my log am I", not "how
        // many match my filter". Other graphs' events are not this log.
        let latest = store.latest_event_offset_in(graph.as_deref())?;
        let lag = (latest - next_offset).max(0);
        let events: Vec<JsonValue> = rows
            .iter()
            .map(quipu::store::events::EventRow::to_json)
            .collect();
        let mut body = json!({
            "events": events,
            "next_offset": next_offset,
            "lag": lag,
        });
        if split {
            body["coverage"] = json!(crate::protection::COVERAGE);
        }
        if let Some(c) = committed {
            body["committed_offset"] = json!(c);
        }
        if graph.is_none() {
            // Read AFTER the page, so a concurrent prune can only raise it.
            let pruned = store.root_events_pruned_through(types.as_deref())?;
            body["pruned_through"] = json!(pruned);
            body["history_lost"] = json!(since < pruned);
        }
        Ok(axum::Json(body))
    })
    .await
}

/// POST /events/commit `{consumer_id, offset}` — durably record a ROOT
/// consumer's cursor. Any offset >= 0 is accepted, including a LOWER one (the
/// explicit replay knob; delivery is at-least-once and consumers dedup by
/// offset).
///
/// A named graph's cursor is committed at `/events/graph/commit`, never here.
/// A server that predates named-graph events would ignore `graph` and upsert
/// the ROOT cursor of that `consumer_id` BEFORE answering, moving a ROOT
/// consumer past events it never received. It answers an unknown route 404 and
/// writes nothing. So `graph` is refused here.
pub(crate) async fn events_commit(
    State(store): State<SharedStore>,
    axum::Json(input): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    if input.get("graph").is_some() {
        return Err(quipu::Error::InvalidValue(
            "/events/commit records ROOT cursors; commit a named graph's at /events/graph/commit"
                .into(),
        )
        .into());
    }
    commit(store, input, false).await
}

/// POST /events/graph/commit `{consumer_id, graph, offset}` — durably record a
/// consumer's cursor in one registered committed named graph's log.
pub(crate) async fn events_graph_commit(
    State(store): State<SharedStore>,
    axum::Json(input): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    commit(store, input, true).await
}

async fn commit(
    store: SharedStore,
    input: JsonValue,
    named: bool,
) -> Result<axum::Json<JsonValue>, AppError> {
    blocking(move || {
        let consumer_id = input
            .get("consumer_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| quipu::Error::InvalidValue("consumer_id is required".into()))?
            .to_string();
        let offset = input
            .get("offset")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| quipu::Error::InvalidValue("offset (integer) is required".into()))?;
        if offset < 0 {
            return Err(quipu::Error::InvalidValue("offset must be >= 0".into()).into());
        }
        let graph = match (named, input.get("graph")) {
            (false, _) => None,
            (true, Some(JsonValue::String(g))) => Some(g.clone()),
            (true, _) => {
                return Err(quipu::Error::InvalidValue(
                    "/events/graph/commit requires graph (a graph IRI)".into(),
                )
                .into());
            }
        };
        let store = store.lock();
        if let Some(iri) = graph.as_deref()
            && store.committed_graph_id(iri)?.is_none()
        {
            return Err(quipu::Error::InvalidValue(format!(
                "not a registered committed named graph: {iri}"
            ))
            .into());
        }
        let now = quipu::time::now_iso();
        store.commit_consumer_in(&consumer_id, graph.as_deref(), offset, &now)?;
        let mut answer = json!({
            "consumer_id": consumer_id,
            "committed_offset": offset,
        });
        if let Some(g) = graph {
            answer["graph"] = json!(g);
        }
        Ok(axum::Json(answer))
    })
    .await
}

pub(crate) async fn transactions(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(p): Query<TransactionParams>,
) -> Result<axum::response::Response, AppError> {
    use axum::response::IntoResponse;
    #[cfg(unix)]
    if (p.qualified == Some(true) || p.cursor.is_some())
        && let Some(serving) = store.central_reads.get()
    {
        return crate::query_endpoint::composed::history::transactions(
            serving.clone(),
            headers,
            p.since,
            p.limit,
            p.cursor,
        )
        .await;
    }
    let client = super::query_usage::client(&headers);
    blocking(move || {
        // READ POOL (aegis-4cfnck): list_transactions* is SELECT-only.
        let waiting = std::time::Instant::now();
        let store = store.read();
        let _timing = StoreTiming::acquired(client, "/transactions", waiting.elapsed());
        // Cursor for pollers (Shantytown's event subscription): `?since=<tx>`
        // returns only newer transactions so a watermarked poll is O(new), not
        // O(whole log). No params -> the full log, preserving prior behaviour.
        let txns = if p.since.is_none() && p.limit.is_none() {
            store.list_transactions()?
        } else {
            store.list_transactions_since(
                p.since.unwrap_or(0),
                p.limit.unwrap_or(1000).clamp(1, 10_000),
            )?
        };
        let entries: Vec<JsonValue> = txns
            .iter()
            .map(|t| {
                Ok(
                    json!({ "id": t.id, "timestamp": t.timestamp, "actor": t.actor,
                    "source": t.source, "authenticated": store.transaction_auth(t.id)?,
                    "declared": store.transaction_declarations_disclosed(t.id)?,
                    "provenance": store.transaction_provenance(t.id)? }),
                )
            })
            .collect::<quipu::Result<_>>()?;
        Ok(axum::Json(json!({ "transactions": entries, "count": entries.len() })).into_response())
    })
    .await
}

#[cfg(test)]
#[path = "feed_fault_tests.rs"]
mod feed_fault_tests;
#[cfg(test)]
#[path = "feed_graph_events_tests.rs"]
mod feed_graph_events_tests;
#[cfg(test)]
#[path = "feed_read_pool_tests.rs"]
mod feed_read_pool_tests;
