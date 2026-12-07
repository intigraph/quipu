//! Auto-embedding support for entity writes.
//!
//! Provides the [`EmbeddingProvider`] trait for pluggable embedding backends
//! (e.g. Bobbin's ONNX pipeline) and [`build_entity_text`] for constructing
//! embeddable text from an entity's current facts.
//!
//! When `auto_embed` is enabled in config and an `EmbeddingProvider` is
//! attached to the [`Store`], entities are automatically embedded after
//! each successful transaction.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::error::Result;
use crate::namespace;
use crate::store::Store;
use crate::types::{Op, Value};

use super::store::Datum;
mod text_facts;

/// Trait for pluggable embedding backends.
///
/// Implementations must be `Send + Sync` so the provider can be shared
/// via `Arc<dyn EmbeddingProvider>` across threads and subsystems.
pub trait EmbeddingProvider: Send + Sync {
    /// A provider may declare its actual loaded bytes. Legacy providers remain valid.
    fn recipe(&self) -> Option<crate::embedding_runtime::EmbeddingRecipe> {
        None
    }

    /// Embed a single text string.
    fn embed_text(&self, text: &str) -> Result<Vec<f32>>;

    /// Embed a batch of texts. The default calls `embed_text` in a loop;
    /// backends with native batching should override for efficiency.
    fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        texts.iter().map(|t| self.embed_text(t)).collect()
    }

    /// Return the embedding dimension (e.g. 384 for all-MiniLM-L6-v2).
    fn dimension(&self) -> usize;
}

/// What to configure when no [`EmbeddingProvider`] is attached (quipu #53).
///
/// "No embedding provider configured" on its own sent a user through the
/// `--features onnx` rebuild, the model download and the config file one at a
/// time, because the error named none of them. Every site that discovers a
/// missing provider appends this, so the fix is in the message rather than in
/// the reader's head.
pub const NO_PROVIDER_HELP: &str = "\
no embedding provider configured — semantic search is unavailable.

Building with `--features onnx` supplies the ONNX RUNTIME only; it does not
supply a model. A provider needs BOTH model files on disk AND the paths to
them in `.bobbin/config.toml`:

    [quipu.embedding]
    auto_embed = true
    model_path = \"models/all-MiniLM-L6-v2/onnx/model.onnx\"
    tokenizer_path = \"models/all-MiniLM-L6-v2/tokenizer.json\"
    dimension = 384

Native CLI writes, including `quipu knot`, and server writes automatically
embed when a provider is configured, unless `auto_embed = false` is explicit.
Server inference drains outside the writer lock. Staged imports report their
own embedding readiness; loading a graph is not evidence that an index exists.
Existing unindexed data may need an explicit bounded backfill.
See docs/book/src/concepts/embeddings.md.";

/// Build embeddable text for an entity from its current facts.
///
/// Text is constructed in priority order:
/// 1. `rdfs:label` — the entity's display name
/// 2. `rdf:type` — type display labels, falling back to IRI local names
/// 3. One-hop `runs_on` / `hosted_on` object display labels
/// 4. Comments and other literal properties, bounded to 512 characters
///
/// Returns an empty string if the entity has no facts (fully retracted).
pub fn build_entity_text(store: &Store, entity_id: i64) -> Result<String> {
    build_entity_text_with_named(store, entity_id, store.search_config().named_graphs)
}

/// Prepare graph vectors explicitly while automatic named-graph embedding is
/// disabled. The bounded maintenance caller owns pacing and stale-text checks.
pub fn build_entity_text_for_graph_backfill(store: &Store, entity_id: i64) -> Result<String> {
    build_entity_text_with_named(store, entity_id, true)
}

fn build_entity_text_with_named(store: &Store, entity_id: i64, named: bool) -> Result<String> {
    // ROOT facts define the text of any entity that has them. An entity
    // that exists only in named graphs used
    // to build no text and was never embedded, which hid whole graphs from
    // search (aegis-rcz5ib.10); fall back to its named-graph facts.
    let mut facts = text_facts::load(store, entity_id, Some(crate::schema::ROOT_GRAPH))?;
    let mut graph = Some(crate::schema::ROOT_GRAPH);
    if facts.is_empty() && named && store.entity_is_named_graph_only(entity_id)? {
        facts = text_facts::load(store, entity_id, None)?;
        graph = None;
    }
    text_from_facts(store, &facts, graph)
}

pub(crate) fn build_entity_text_in_graph(store: &Store, entity: i64, graph: i64) -> Result<String> {
    Ok(build_entity_document_in_graph(store, entity, graph)?.text)
}

#[derive(Default)]
pub(crate) struct EntityDocument {
    pub text: String,
    pub label: String,
    pub types: String,
    pub locations: String,
}

pub(crate) fn build_entity_document_in_graph(
    store: &Store,
    entity: i64,
    graph: i64,
) -> Result<EntityDocument> {
    document_from_facts(
        store,
        &text_facts::load(store, entity, Some(graph))?,
        Some(graph),
    )
}

fn text_from_facts(
    store: &Store,
    facts: &[crate::types::Fact],
    graph: Option<i64>,
) -> Result<String> {
    Ok(document_from_facts(store, facts, graph)?.text)
}

fn document_from_facts(
    store: &Store,
    facts: &[crate::types::Fact],
    graph: Option<i64>,
) -> Result<EntityDocument> {
    if facts.is_empty() {
        return Ok(EntityDocument::default());
    }

    // The newest transaction wins, excluding superseded plain assertions
    // (hq-xqc). Comments asserted together are a description cohort, not
    // competing updates: keep every distinct value tied at that transaction
    // in stable lexical order, never concatenate older transaction history.
    let mut label: Option<(i64, String)> = None;
    let mut comments: Option<(i64, BTreeSet<String>)> = None;
    let mut types = Vec::new();
    let mut literals = Vec::new();
    let mut locations = BTreeSet::new();
    let location_predicates =
        ["runs_on", "hosted_on"].map(|name| store.lookup(&format!("{}{name}", store.base_ns())));
    let location_predicates = location_predicates
        .into_iter()
        .collect::<Result<Vec<_>>>()?;

    let rdfs_label = store.lookup(&format!("{}label", namespace::RDFS))?;
    let rdfs_comment = store.lookup(&format!("{}comment", namespace::RDFS))?;
    let rdf_type = store.lookup(namespace::RDF_TYPE)?;
    // Configured exclusions apply HERE, in the one place every text builder
    // shares (inline, deferred collect, deferred staleness re-check, graph
    // backfill, linkage). If only the collect path excluded a predicate, the
    // deferred apply would rebuild different text, judge every vector stale and
    // leave the entity with no embedding at all (aegis-jio5.2).
    let mut excluded = BTreeSet::new();
    for iri in &store.embedding_config().exclude_predicates {
        if let Some(id) = store.lookup(iri)? {
            excluded.insert(id);
        }
    }

    for fact in facts {
        if excluded.contains(&fact.attribute) {
            continue;
        }
        if Some(fact.attribute) == rdfs_label {
            if let Value::Str(s) = &fact.value
                && label.as_ref().is_none_or(|(t, _)| fact.tx >= *t)
            {
                label = Some((fact.tx, s.clone()));
            }
        } else if Some(fact.attribute) == rdfs_comment {
            if let Value::Str(s) = &fact.value {
                if comments.as_ref().is_none_or(|(tx, _)| fact.tx > *tx) {
                    comments = Some((fact.tx, BTreeSet::new()));
                }
                if let Some((tx, values)) = &mut comments
                    && fact.tx == *tx
                {
                    values.insert(s.clone());
                }
            }
        } else if Some(fact.attribute) == rdf_type {
            if let Value::Ref(type_id) = &fact.value
                && let Ok(iri) = store.resolve(*type_id)
            {
                // Use the local name after the last / or #
                let local = iri
                    .rsplit_once('/')
                    .or_else(|| iri.rsplit_once('#'))
                    .map_or(iri.as_str(), |(_, local)| local);
                types.push(
                    location::display_label(store, *type_id, graph, rdfs_label, &excluded)?
                        .unwrap_or_else(|| local.to_string()),
                );
            }
        } else if location_predicates.contains(&Some(fact.attribute))
            && matches!(fact.value, Value::Ref(_))
        {
            if let Value::Ref(id) = &fact.value
                && let Some(label) =
                    location::display_label(store, *id, graph, rdfs_label, &excluded)?
            {
                locations.insert(label);
            }
        } else {
            match &fact.value {
                Value::Str(s) => literals.push(s.clone()),
                // Embed the LEXICAL form only — the tag/datatype is metadata,
                // not text a human wrote.
                Value::Lang { lexical, .. } | Value::Typed { lexical, .. } => {
                    literals.push(lexical.clone());
                }
                Value::Int(n) => literals.push(n.to_string()),
                Value::Float(f) => literals.push(f.to_string()),
                Value::Bool(b) => literals.push(b.to_string()),
                Value::Ref(_) | Value::Bytes(_) | Value::Triple(_) => {}
            }
        }
    }

    let mut parts = Vec::new();
    let label = label.map_or_else(String::new, |(_, value)| value);
    if !label.is_empty() {
        parts.push(label.clone());
    }
    types.sort();
    types.dedup();
    let types = types.join(", ");
    if !types.is_empty() {
        parts.push(format!("type: {types}"));
    }
    let locations = locations.into_iter().collect::<Vec<_>>().join(", ");
    if !locations.is_empty() {
        parts.push(format!("located in: {locations}"));
    }
    let prefix = parts.join(" | ");
    let mut details = Vec::new();
    if let Some((_, values)) = comments {
        details.extend(values);
    }
    details.extend(literals);
    let details: String = details.join(". ").chars().take(512).collect();
    let text = if details.is_empty() {
        prefix
    } else if prefix.is_empty() {
        details
    } else {
        format!("{prefix}. {details}")
    };
    Ok(EntityDocument {
        text,
        label,
        types,
        locations,
    })
}

/// Collect unique entity IDs touched in a set of datums.
pub(crate) fn touched_entity_ids(datums: &[Datum]) -> Vec<i64> {
    let mut seen = BTreeSet::new();
    for d in datums {
        seen.insert(d.entity);
    }
    seen.into_iter().collect()
}

/// Embed work collected under the store lock, to be computed OUTSIDE it.
///
/// The ONNX embed of episode content is multi-second CPU work; running it
/// while holding the global store mutex let a sustained write flood starve
/// every reader (the mfg0 incident's write-side driver). The
/// text a deferred embed was built from travels with the work so the apply
/// step can detect staleness: if another transaction changed the entity in
/// the window between collect and apply, the stale vector is SKIPPED — the
/// later writer's own embed pass owns that entity now.
#[derive(Debug)]
pub struct DeferredEmbed {
    /// `(entity_id, text-as-of-collect)` for each entity needing a vector.
    items: Vec<(i64, String, Option<i64>)>,
    /// The originating transaction's timestamp; vectors carry it so the
    /// deferred path stamps embeddings exactly as the inline path would.
    timestamp: String,
}

impl DeferredEmbed {
    pub(crate) fn for_graph(items: Vec<(i64, String)>, graph: i64, timestamp: &str) -> Self {
        Self {
            items: items
                .into_iter()
                .map(|(e, t)| (e, t, Some(graph)))
                .collect(),
            timestamp: timestamp.into(),
        }
    }

    /// The texts to embed, in item order — feed to
    /// [`EmbeddingProvider::embed_batch`] outside the lock, then hand the
    /// vectors to [`Store::apply_deferred_embed`](crate::Store::apply_deferred_embed).
    #[must_use]
    pub fn texts(&self) -> Vec<&str> {
        self.items.iter().map(|(_, t, _)| t.as_str()).collect()
    }

    /// True when there is nothing to embed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Fold another batch of work into this one (multiple transactions before
    /// a drain). Later items win on staleness anyway, so order is preserved
    /// but not load-bearing.
    pub(crate) fn merge(&mut self, mut other: DeferredEmbed) {
        self.items.append(&mut other.items);
        self.timestamp = other.timestamp;
    }
}

/// Phase 1 of auto-embed, run UNDER the store lock: close retired embeddings
/// (cheap `SQLite` writes) and build the texts to embed. The expensive
/// `embed_batch` is deliberately NOT here — the caller runs it lock-free and
/// then applies via [`apply_deferred_embed`].
pub(crate) fn collect_embed_work(
    store: &Store,
    entity_ids: &[i64],
    timestamp: &str,
    datums: &[Datum],
) -> Result<DeferredEmbed> {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::Embedding);
    // Route vector writes through the configured backend (LanceDB, delegate,
    // or built-in SQLite) so auto-embed works with any vector backend.
    let vs = store.vector_store();

    // Determine which entities had retractions (need close_embedding).
    let retracted: BTreeSet<i64> = datums
        .iter()
        .filter(|d| d.op == Op::Retract)
        .map(|d| d.entity)
        .collect();

    // Snapshot replacement includes unchanged entities. Reuse their vectors
    // when the text matches; a missing vector is still healed on republication.
    let mut items: Vec<(i64, String, Option<i64>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for &eid in entity_ids {
        seen.insert(eid);
        let (text, unchanged) = {
            let _text = crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingText);
            let text = build_entity_text(store, eid)?;
            let unchanged = !text.is_empty()
                && vs.current_embedding_text(eid)?.as_deref() == Some(text.as_str());
            (text, unchanged)
        };
        if text.is_empty() {
            if retracted.contains(&eid) {
                let _apply =
                    crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
                vs.close_embedding(eid, timestamp)?;
            }
            continue;
        }
        if unchanged {
            continue;
        }
        // Close the old embedding before creating a new one.
        {
            let _apply =
                crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
            vs.close_embedding(eid, timestamp)?;
        }
        items.push((eid, text, None));
    }

    // Close embeddings for retracted entities the caller did not list.
    for &eid in retracted.difference(&seen) {
        let _apply = crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
        vs.close_embedding(eid, timestamp)?;
    }

    Ok(DeferredEmbed {
        items,
        timestamp: timestamp.to_string(),
    })
}

/// Phase 3 of the deferred path, run under a fresh store lock: write the
/// vectors computed outside it. STALENESS CHECK per entity: the current
/// entity text is rebuilt and compared against the text the vector was
/// computed from; on mismatch the vector is skipped — a later transaction
/// touched the entity and its own embed pass (inline or deferred) owns the
/// current state. Writing the stale vector anyway would silently regress the
/// embedding to pre-update text.
///
/// Returns the number of embeddings written.
pub(crate) fn apply_deferred_embed(
    store: &Store,
    work: &DeferredEmbed,
    embeddings: &[Vec<f32>],
) -> Result<usize> {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::Embedding);
    let vs = store.vector_store();
    let mut written = 0;
    let dimension = store.embedding_provider().map(|p| p.dimension());
    if embeddings.len() != work.items.len()
        || embeddings
            .iter()
            .any(|v| v.iter().any(|f| !f.is_finite()) || dimension.is_some_and(|d| v.len() != d))
    {
        return Err(crate::Error::InvalidValue(
            "embedding provider returned incomplete, non-finite or wrong-dimensional vectors"
                .into(),
        ));
    }
    for ((eid, text, graph), emb) in work.items.iter().zip(embeddings.iter()) {
        let recheck =
            crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingRecheck);
        if let Some(graph) = graph {
            let elsewhere: bool = store.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g!=?2 AND op=1 AND valid_to IS NULL)",
                rusqlite::params![eid, graph], |r| r.get(0),
            )?;
            if elsewhere {
                continue; // an adopted or other graph now owns this entity
            }
        }
        let current = match graph {
            Some(g) => build_entity_text_in_graph(store, *eid, *g)?,
            None => build_entity_text(store, *eid)?,
        };
        if current != *text {
            continue; // stale — a newer writer owns this entity's embedding
        }
        drop(recheck);
        let _apply = crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
        store.mark_named_search_embedding(*eid)?;
        vs.embed_entity(*eid, text, emb, &work.timestamp)?;
        written += 1;
    }
    Ok(written)
}

/// Auto-embed entities after a transaction (the INLINE path — collect, embed
/// and write all under the caller's lock; the CLI and library default).
/// Entities are processed in batches of `batch_size` for efficiency.
/// Returns the number of entities embedded.
pub(crate) fn auto_embed_entities(
    store: &Store,
    provider: &Arc<dyn EmbeddingProvider>,
    entity_ids: &[i64],
    timestamp: &str,
    batch_size: usize,
    datums: &[Datum],
) -> Result<usize> {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::Embedding);
    let work = collect_embed_work(store, entity_ids, timestamp, datums)?;
    let vs = store.vector_store();

    let batch_sz = if batch_size == 0 { 32 } else { batch_size };
    let mut embedded = 0;

    for chunk in work.items.chunks(batch_sz) {
        let texts: Vec<&str> = chunk.iter().map(|(_, t, _)| t.as_str()).collect();
        let embeddings = provider.embed_batch(&texts)?;

        for ((eid, text, _), emb) in chunk.iter().zip(embeddings.iter()) {
            let _apply =
                crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
            store.mark_named_search_embedding(*eid)?;
            vs.embed_entity(*eid, text, emb, timestamp)?;
            embedded += 1;
        }
    }

    Ok(embedded)
}

#[cfg(test)]
mod location_tests;
#[cfg(test)]
mod tests;

mod location;
