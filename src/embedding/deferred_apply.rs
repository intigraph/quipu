//! Deferred embedding application under the writer, in one savepoint.
use super::{DeferredEmbed, build_entity_text, build_entity_text_in_graph};
use crate::error::Result;
use crate::store::Store;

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
    // One savepoint for the whole batch: outside a transaction every vector
    // and named-search row was its own SQLite commit, so the writer paid one
    // journal sync per statement, twice per entity, while holding the lock.
    super::writes::committed_batch(store, |counts| {
        apply_deferred_items(store, work, embeddings, counts)
    })
}

/// Run `work` in a named savepoint: released on success, rolled back on error.
pub(super) fn in_savepoint<T>(
    store: &Store,
    name: &str,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    store.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
    let result = work();
    let _commit = crate::episode_profile::phase(crate::episode_profile::Phase::EmbeddingApply);
    let finished = if result.is_ok() {
        crate::store::release::settle(
            &store.conn,
            store.conn.execute_batch(&format!("RELEASE {name}")),
        )
    } else {
        crate::store::release::rollback_release(&store.conn, name)
    };
    let value = result?;
    finished?;
    Ok(value)
}

fn apply_deferred_items(
    store: &Store,
    work: &DeferredEmbed,
    embeddings: &[Vec<f32>],
    counts: &mut crate::metrics::vector_writes::Counts,
) -> Result<usize> {
    let mut written = 0;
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
        written += super::writes::insert(store, counts, *eid, text, emb, &work.timestamp)?;
    }
    Ok(written)
}
