//! Mutating tools: `quipu_retract`, `quipu_set`, `quipu_retract_episode`,
//! `quipu_episode`.

use serde_json::Value as JsonValue;

use crate::episode::{self, Episode};
use crate::error::{Error, Result};
use crate::store::Store;
use crate::store::ops::OrphanPolicy;
use crate::types::Fact;

use crate::mcp::value_to_json;

fn refuse_graph(operation: &str, input: &JsonValue) -> Result<()> {
    if input.get("graph").is_some() {
        return Err(Error::InvalidValue(format!(
            "{operation} operates only on the ROOT/default graph; the 'graph' field is \
             unsupported. Omit it for ROOT, or use a graph-scoped /update for named graphs."
        )));
    }
    Ok(())
}

/// MCP tool: `quipu_retract` -- Retract facts for an entity.
///
/// Input: `{ "entity": "<IRI>", "predicate"?: "<IRI>", "value"?: <object-value>,
///           "timestamp"?: "...", "actor"?: "..." }`. `predicate` and `value`
/// narrow the scope; supplying all three retracts exactly ONE `(e, a, v)`
/// statement (aegis-arup ask 1 — episode granularity was the finest handle
/// available, which is what forced a 16x blast radius and the identity-losing
/// rebuild that followed).
///
/// Refused, nothing written, when the retraction leaves a node newly missing a
/// value a reject shape requires (aegis-gxfm); see the store's retraction gate.
pub fn tool_retract(store: &mut Store, input: &JsonValue) -> Result<JsonValue> {
    refuse_graph("/retract", input)?;
    let entity_iri = input
        .get("entity")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::InvalidValue("missing 'entity' IRI parameter".into()))?;

    let entity_id = store
        .lookup(entity_iri)?
        .ok_or_else(|| Error::InvalidValue(format!("entity not found: {entity_iri}")))?;

    let predicate_id = if let Some(pred_iri) = input.get("predicate").and_then(|v| v.as_str()) {
        Some(
            store
                .lookup(pred_iri)?
                .ok_or_else(|| Error::InvalidValue(format!("predicate not found: {pred_iri}")))?,
        )
    } else {
        None
    };

    let now = crate::time::now_iso();
    let timestamp = input
        .get("timestamp")
        .and_then(|v| v.as_str())
        .unwrap_or(&now);

    let actor = input.get("actor").and_then(|v| v.as_str());

    // With entity + predicate + value this is TRIPLE-LEVEL retraction: exactly
    // one statement, instead of "retract the whole episode and rebuild"
    // (aegis-arup).
    let value = match input.get("value") {
        Some(v) => Some(crate::mcp::json_to_value(store, v)?),
        None => None,
    };

    let (tx_id, count) = store.retract_triples(
        entity_id,
        predicate_id,
        value.as_ref(),
        timestamp,
        actor,
        input
            .get("allow_orphan")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        // aegis-byn4fn: a caller may name the producer key; absent one, the
        // store derives `retract:<actor>` rather than the old constant.
        input.get("source").and_then(|v| v.as_str()),
    )?;

    Ok(serde_json::json!({
        "tx_id": tx_id,
        "retracted": count,
        "entity": entity_iri
    }))
}

/// MCP tool: `quipu_set` -- Atomic single-call supersede.
///
/// Sets `(entity, predicate)` to exactly `value`: every current object on that
/// predicate is retracted and the new value asserted in ONE transaction, so
/// re-parenting (`reports_to` A -> B) is one call with no window where the
/// predicate is empty and no way to end up multi-valued by forgetting the
/// retract half.
///
/// Input: `{ "entity": "<iri>", "predicate": "<iri>", "value": <object>,
///           "timestamp"?: "...", "actor"?: "..." }`.
/// The value uses the same shape discipline as `/retract`:
/// a bare string is a LITERAL; an edge must be `{"iri": "..."}`. A bare
/// string aimed at a Ref-holding or IRI-shaped target is a loud error, not a
/// mis-shaped write.
///
/// Output: `{ "tx_id", "retracted": N, "asserted": 0|1, "entity", "predicate" }`.
/// Setting the already-sole-current value is an idempotent no-op
/// (`tx_id: 0, retracted: 0, asserted: 0`).
///
/// SINGLE-VALUE semantics: ALL current objects are replaced. For
/// add-without-remove, assert via `/knot`.
///
/// The entity must already exist (same rule as `/retract` — /set on a typo'd
/// IRI must not mint an unlabelled orphan node). The predicate MAY be new:
/// first-time `set` of a property is a legitimate write.
pub fn tool_set(store: &mut Store, input: &JsonValue) -> Result<JsonValue> {
    refuse_graph("/set", input)?;
    let entity_iri = input
        .get("entity")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::InvalidValue("missing 'entity' IRI parameter".into()))?;

    let entity_id = store
        .lookup(entity_iri)?
        .ok_or_else(|| Error::InvalidValue(format!("entity not found: {entity_iri}")))?;

    let predicate_iri = input
        .get("predicate")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::InvalidValue("missing 'predicate' IRI parameter".into()))?;
    let predicate_id = store.intern(predicate_iri)?;

    let value_json = input
        .get("value")
        .ok_or_else(|| Error::InvalidValue("missing 'value' parameter".into()))?;
    let value = crate::mcp::json_to_value(store, value_json)?;
    // {"str": ...} is a STATED literal intent — it disarms the bare-string
    // IRI-shape heuristic (json_to_value collapses both spellings, so the
    // distinction must be carried explicitly).
    let explicit_str = value_json
        .get("str")
        .and_then(serde_json::Value::as_str)
        .is_some();

    let now = crate::time::now_iso();
    let timestamp = input
        .get("timestamp")
        .and_then(|v| v.as_str())
        .unwrap_or(&now);
    let actor = input.get("actor").and_then(|v| v.as_str());

    let (tx_id, retracted, asserted) = store.set_triple(
        entity_id,
        predicate_id,
        value,
        timestamp,
        actor,
        explicit_str,
        // aegis-byn4fn: as above — `set:<actor>` when the caller names nothing.
        input.get("source").and_then(|v| v.as_str()),
    )?;

    Ok(serde_json::json!({
        "tx_id": tx_id,
        "retracted": retracted,
        "asserted": asserted,
        "entity": entity_iri,
        "predicate": predicate_iri
    }))
}

/// MCP tool: `quipu_retract_episode` -- Episode-scoped logical retraction (aegis-hxb).
///
/// Retracts every currently-active fact contributed by an episode's ingest,
/// using the existing bitemporal `Op::Retract`/`valid_to` close path. Logical,
/// not physical: time-travel queries still show the retracted facts. Entities
/// and facts from other episodes are untouched (see [`Store::retract_episode`]).
///
/// Input: `{ "episode": "<name>", "timestamp"?: "...", "actor"?: "...",
///            "on_orphan"?: "preserve" | "refuse" | "allow" }`.
/// `episode_id` and `name` are accepted as aliases for `episode`;
/// `orphan_policy` for `on_orphan`.
/// Output: `{ "tx_id", "retracted": <count>, "episode": "<name>",
///            "statements": [{ "entity", "predicate", "value" }, ...],
///            "on_orphan", "identity_preserved": <count>,
///            "identity_preserved_statements": [...],
///            "identity_orphans": <count>,
///            "identity_orphan_entities": [{ "entity", "lost_label",
///                                           "lost_type" }, ...] }`.
///
/// **Ghost nodes (aegis-arup).** Identity triples are ordinary facts, so
/// scope-only retraction strips `rdfs:label` / `rdf:type` from any node this
/// episode named while edges from other episodes keep it alive — a node that
/// answers predicate queries and is invisible to every label scan and type
/// query. `on_orphan` decides the contract; it defaults to `preserve`, which
/// keeps identity alive for nodes that retain surviving references. Whatever
/// the policy, `identity_orphans` names the affected nodes: a caller can now
/// tell a cleanup from a mutilation, which a bare `{"retracted": N}` could not.
///
/// Idempotent: retracting an already-retracted (or unknown) episode returns
/// `retracted: 0` and changes nothing.
///
/// **Shapes (aegis-gxfm).** The whole retraction is refused, with the
/// violations listed and nothing written, when it leaves a node that is still
/// typed (another writer asserts its type, or `preserve` kept it) missing a
/// value a reject shape requires (`sh:minCount`, `sh:hasValue`). A node the
/// episode removes entirely is not judged: no shape targets it any more. Emit
/// shapes only queue `shacl.violation` events. `on_orphan` does not override
/// this; `shacl.validate_on_write = false` turns the check off store-wide.
///
/// **Auth (hq-azs / hq-otm).** Retraction is a write, and a *more* sensitive one
/// than assertion — it removes facts from current views. The HTTP route
/// (`/episode/retract`) is registered in `http_auth::WRITE_ENDPOINTS`, so today
/// it honours read-only mode and the bearer token exactly like other writes.
/// When per-principal scopes (hq-azs) and crew identity (hq-otm) land,
/// retraction should require an elevated/authorized principal rather than the
/// same token that gates assertion.
pub fn tool_retract_episode(store: &mut Store, input: &JsonValue) -> Result<JsonValue> {
    let episode_name = input
        .get("episode")
        .or_else(|| input.get("episode_id"))
        .or_else(|| input.get("name"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            Error::InvalidValue("missing 'episode' (or 'episode_id') parameter".into())
        })?;

    let now = crate::time::now_iso();
    let timestamp = input
        .get("timestamp")
        .and_then(|v| v.as_str())
        .unwrap_or(&now);

    let actor = input.get("actor").and_then(|v| v.as_str());

    let policy = match input
        .get("on_orphan")
        .or_else(|| input.get("orphan_policy"))
        .and_then(|v| v.as_str())
    {
        Some(s) => OrphanPolicy::parse(s).ok_or_else(|| {
            Error::InvalidValue(format!(
                "invalid 'on_orphan': {s:?} (expected preserve | refuse | allow)"
            ))
        })?,
        None => OrphanPolicy::default(),
    };

    let outcome = store.retract_episode_with_policy(episode_name, timestamp, actor, policy)?;

    fn to_statement(store: &Store, f: &Fact) -> JsonValue {
        serde_json::json!({
            "entity": store.resolve(f.entity).unwrap_or_default(),
            "predicate": store.resolve(f.attribute).unwrap_or_default(),
            "value": value_to_json(store, &f.value),
        })
    }

    let statements: Vec<JsonValue> = outcome
        .retracted
        .iter()
        .map(|f| to_statement(store, f))
        .collect();
    let preserved: Vec<JsonValue> = outcome
        .preserved_identity
        .iter()
        .map(|f| to_statement(store, f))
        .collect();
    let orphans: Vec<JsonValue> = outcome
        .orphans
        .iter()
        .map(|o| {
            serde_json::json!({
                "entity": store.resolve(o.entity).unwrap_or_default(),
                "lost_label": o.lost_label,
                "lost_type": o.lost_type,
            })
        })
        .collect();

    Ok(serde_json::json!({
        "tx_id": outcome.tx_id,
        "retracted": outcome.retracted.len(),
        "episode": episode_name,
        "statements": statements,
        // aegis-arup: the caller must be able to tell a cleanup from a
        // mutilation. Under `preserve` these nodes kept their identity; under
        // `allow` they are now ghosts and need an identity re-post.
        "on_orphan": outcome.policy.as_str(),
        "identity_preserved": preserved.len(),
        "identity_preserved_statements": preserved,
        "identity_orphans": orphans.len(),
        "identity_orphan_entities": orphans
    }))
}

/// MCP tool: `quipu_episode` -- Ingest structured knowledge from an agent episode.
pub fn tool_episode(store: &mut Store, input: &JsonValue) -> Result<JsonValue> {
    crate::time::check_request_deadline()?;
    let ep: Episode = serde_json::from_value(input.clone())
        .map_err(|e| Error::InvalidValue(format!("invalid episode JSON: {e}")))?;

    // Provenance time is a server attestation, not caller-authored episode
    // content. Ignore any legacy `timestamp` field at this trust boundary.
    let timestamp = crate::time::now_iso();

    // Apply the configured entity-resolution policy so dedup fires on ingest
    // (hq-uye). Opts are cloned out of the store before the &mut borrow.
    let opts = super::episode_admission::options(store, input)?;
    // Mint IRIs under the CONFIGURED namespace, not the hardcoded aegis default
    // (aegis-4h3x). Read before the &mut borrow, same as opts.
    let base_ns = store.base_ns().to_string();
    // Closed-vocabulary gate (aegis-hpav5). Run before resolution/ingest so an
    // unknown type cannot mint an entity, provenance, or content hash.
    crate::vocabulary::enforce_episode_types(
        store,
        ep.nodes.iter().filter_map(|n| n.node_type.as_deref()),
        &base_ns,
    )?;
    let result =
        episode::ingest_episode_with_resolution(store, &ep, &timestamp, &base_ns, Some(&opts))
            .map_err(request_timeout_if_expired)?;
    Ok(episode_json(&result, &ep.name))
}

/// A `QueryTimeout` raised because the ambient request budget ran out is the
/// request's timeout, reported with the request's budget (aegis-xi0, PR536).
fn request_timeout_if_expired(error: Error) -> Error {
    match (error, crate::time::request_deadline()) {
        (Error::QueryTimeout { .. }, Some(deadline)) if deadline.passed() => {
            deadline.request_timeout()
        }
        (other, _) => other,
    }
}

fn episode_json(result: &episode::IngestResult, name: &str) -> JsonValue {
    serde_json::json!({
        "tx_id": result.tx_id,
        "count": result.count,
        // BRANCH ON THIS, NOT ON `count`. `unchanged` means the
        // identical episode was already recorded — success, and the answer a
        // caller retrying after a lost response needs. `count: 0` alone cannot
        // say that, and reads as a failed write.
        "outcome": result.outcome.as_str(),
        "episode": name,
        "resolution_hints": crate::mcp::resolution_hints_json(&result.resolution_hints),
        "resolution_contentions":
            crate::mcp::resolution_contentions_json(&result.resolution_contentions)
    })
}

/// An episode prepared on a read connection, waiting for the writer.
///
/// Phase 0 of a two-phase `/episode` (aegis-xi0). Resolution is advisory when
/// it is not strict, and it is the expensive part (one embedding and a label
/// scan per node), so it runs without holding the single writer. The commit
/// revalidates it against what was written in between.
#[derive(Debug)]
pub struct PreparedEpisode {
    episode: Episode,
    resolution: Option<(
        crate::resolution::ResolutionGeneration,
        crate::resolution::EpisodeResolution,
    )>,
    admission: Option<crate::episode::preparation::PreparedAdmission>,
    timestamp: String,
}

/// Prepare advisory resolution on a reader. Strict or disabled resolution
/// retains the single-phase contract for library callers.
///
/// # Errors
/// Propagates vocabulary, input and resolution failures.
pub fn tool_episode_prepare(store: &Store, input: &JsonValue) -> Result<Option<PreparedEpisode>> {
    prepare_episode(store, input, false)
}

/// Also prepare active SHACL policies when HTTP entity resolution is off.
/// The caller must commit through the ordinary authorized writer scope.
///
/// # Errors
/// Propagates the same input and snapshot failures as [`tool_episode_prepare`].
pub fn prepare_http_episode(store: &Store, input: &JsonValue) -> Result<Option<PreparedEpisode>> {
    prepare_episode(store, input, true)
}

fn prepare_episode(
    store: &Store,
    input: &JsonValue,
    allow_shacl_only: bool,
) -> Result<Option<PreparedEpisode>> {
    crate::time::check_request_deadline()?;
    store
        .query_snapshot(|_| prepare_episode_in_snapshot(store, input, allow_shacl_only))
        .map_err(request_timeout_if_expired)?
}

fn prepare_episode_in_snapshot(
    store: &Store,
    input: &JsonValue,
    allow_shacl_only: bool,
) -> Result<Option<PreparedEpisode>> {
    crate::time::check_request_deadline()?;
    let opts = super::episode_admission::options(store, input)?;
    if opts.strict_mode || (!opts.enabled && !allow_shacl_only) {
        return Ok(None);
    }
    let episode: Episode = serde_json::from_value(input.clone())
        .map_err(|e| Error::InvalidValue(format!("invalid episode JSON: {e}")))?;
    let base_ns = store.base_ns().to_string();
    let resolution = if opts.enabled {
        crate::vocabulary::enforce_episode_types(
            store,
            episode.nodes.iter().filter_map(|n| n.node_type.as_deref()),
            &base_ns,
        )?;
        let read_at = crate::resolution::ResolutionGeneration::of(store)?;
        let resolved =
            crate::resolution::resolve_episode_nodes(store, &episode.nodes, &base_ns, &opts)
                .map_err(request_timeout_if_expired)?;
        Some((read_at, resolved))
    } else {
        None
    };
    let timestamp = crate::time::now_iso();
    let admission = crate::episode::preparation::prepare(store, &episode, &timestamp, &base_ns)?;
    if resolution.is_none() && admission.is_none() {
        return Ok(None);
    }
    Ok(Some(PreparedEpisode {
        episode,
        resolution,
        admission,
        timestamp,
    }))
}

/// Phase 1: under the writer, revalidate a prepared resolution and commit.
///
/// The configuration, vocabulary and namespace are read again here, so the
/// commit is governed by the writer's state, not the reader's. If the frozen
/// layers changed or the configuration became strict, resolution runs again in
/// full under the writer, which is the single-phase behaviour.
///
/// # Errors
/// The same refusals and failures as [`tool_episode`].
pub fn tool_episode_commit(store: &mut Store, prepared: PreparedEpisode) -> Result<JsonValue> {
    crate::time::check_request_deadline()?;
    let PreparedEpisode {
        episode: ep,
        resolution,
        admission,
        timestamp,
    } = prepared;
    let timestamp = if admission.is_some() {
        timestamp
    } else {
        crate::time::now_iso()
    };
    let opts = episode::IngestResolutionOpts::from_config(store.resolution_config());
    let base_ns = store.base_ns().to_string();
    crate::vocabulary::enforce_episode_types(
        store,
        ep.nodes.iter().filter_map(|n| n.node_type.as_deref()),
        &base_ns,
    )?;
    if !opts.enabled && !opts.strict_mode && resolution.is_none() {
        let result = episode::ingest_episode_unresolved_prepared(
            store, &ep, &timestamp, &base_ns, admission,
        )
        .map_err(request_timeout_if_expired)?;
        return Ok(episode_json(&result, &ep.name));
    }
    let current = if opts.enabled
        && !opts.strict_mode
        && let Some((read_at, resolved)) = resolution
    {
        crate::resolution::revalidate_episode_resolution(
            store, &ep.nodes, &base_ns, &opts, &read_at, resolved,
        )
        .map_err(request_timeout_if_expired)?
    } else {
        None
    };
    let result = match current {
        Some(resolved) => episode::ingest_episode_resolved_prepared(
            store, &ep, &timestamp, &base_ns, resolved, admission,
        ),
        None => {
            episode::ingest_episode_with_resolution(store, &ep, &timestamp, &base_ns, Some(&opts))
        }
    }
    .map_err(request_timeout_if_expired)?;
    Ok(episode_json(&result, &ep.name))
}
