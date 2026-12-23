//! Stage counts alongside the writes, including snapshot and deferred batches.
use crate::metrics::vector_writes::{Counts, record};
use crate::{Result, Store};
use rusqlite::OptionalExtension;

pub(super) fn committed_batch(
    store: &Store,
    write: impl FnOnce(&mut Counts) -> Result<usize>,
) -> Result<usize> {
    let mut counts = Counts::default();
    let written =
        super::deferred_apply::in_savepoint(store, "quipu_deferred_embed", || write(&mut counts))?;
    // A nested RELEASE can still be rolled back by its caller.
    if written > 0 && store.conn.is_autocommit() {
        record(&counts);
    }
    Ok(written)
}

pub(super) fn insert(
    store: &Store,
    counts: &mut Counts,
    entity: i64,
    text: &str,
    embedding: &[f32],
    timestamp: &str,
) -> Result<usize> {
    if store.vector_delegate.is_some() || store.local_vector_backend.is_some() {
        store
            .vector_store()
            .embed_entity(entity, text, embedding, timestamp)?;
        return Ok(1);
    }
    // Collection already closed the old row. Probe the temporal primary key
    // at apply time so a stale/skipped batch contributes nothing. Compare in
    // SQLite without copying the old input into the metrics registry.
    let previous = store
        .conn
        .prepare_cached(
            "SELECT CASE WHEN typeof(text) = 'text' AND length(CAST(text AS BLOB)) > 0
                     THEN text = ?2 END
         FROM vectors WHERE entity_id = ?1 ORDER BY valid_from DESC LIMIT 1",
        )?
        .query_row(rusqlite::params![entity, text], |r| {
            r.get::<_, Option<bool>>(0)
        })
        .optional()?;
    let rows = store.insert_embedding(entity, text, embedding, timestamp)?;
    let counter = match previous {
        None => &mut counts.first,
        Some(None) => &mut counts.unknown,
        Some(Some(true)) => &mut counts.unchanged,
        Some(Some(false)) => &mut counts.changed,
    };
    *counter += rows as u64;
    Ok(rows)
}
