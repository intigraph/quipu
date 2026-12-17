//! Share current-vector scores across broad shards in one search.
//! Sparse probes never enter this path. Readers retain independent snapshots,
//! so a common path and transaction number alone cannot authorize reuse.
use std::collections::HashSet;
use std::sync::OnceLock;

use parking_lot::Mutex;

use super::{current_cache::RowIdentity, members, score_row, squared_norm};
use crate::{Result, Store};

#[derive(PartialEq)]
struct Snapshot {
    store_id: String,
    epoch: (i64, i64),
    query: Vec<u32>,
    current: Vec<RowIdentity>,
}

#[derive(Default)]
pub(crate) struct RequestRanking {
    snapshot: OnceLock<Snapshot>,
    // Physical rows, not owners: several current versions can belong to one entity.
    scores: OnceLock<Vec<Mutex<Option<f64>>>>,
}

impl Snapshot {
    fn read(store: &Store, query: &[f32]) -> Result<Option<Self>> {
        if store.conn.is_autocommit() {
            return Ok(None);
        }
        let Some(epoch) = store.vector_cache_epoch()? else {
            return Ok(None);
        };
        let store_id =
            store
                .conn
                .query_row("SELECT store_id FROM store_identity WHERE id=1", [], |r| {
                    r.get(0)
                })?;
        // Appends and expiry can leave the epoch unchanged. Validate every
        // ordinal and its owner from the covering index in this transaction.
        let current = store.current_vector_identities()?;
        Ok(Some(Self {
            store_id,
            epoch,
            query: query.iter().map(|x| x.to_bits()).collect(),
            current,
        }))
    }
}

impl RequestRanking {
    pub(super) fn score(
        &self,
        store: &Store,
        query: &[f32],
        members: Option<&HashSet<i64>>,
    ) -> Result<Option<Vec<(i64, f64)>>> {
        let Ok(Some(snapshot)) = Snapshot::read(store, query) else {
            crate::time::check_request_deadline()?;
            return Ok(None);
        };
        if let Err(other) = self.snapshot.set(snapshot)
            && self.snapshot.get() != Some(&other)
        {
            return Ok(None);
        }
        let snapshot = self.snapshot.get().expect("snapshot initialized");
        let current = &snapshot.current;
        let scores = self
            .scores
            .get_or_init(|| (0..current.len()).map(|_| Mutex::new(None)).collect());
        let query_norm = squared_norm(query).sqrt();
        // Drive primary-key seeks from a bounded list of missing rowids.
        // CROSS JOIN keeps the small JSON array on the outside of the loop.
        let mut stmt = store.conn.prepare_cached(
            "SELECT j.key, v.embedding FROM json_each(?1) AS j
             CROSS JOIN vectors AS v ON v.rowid = j.value",
        )?;
        let mut out =
            Vec::with_capacity(members.map_or(current.len(), |s| s.len().min(current.len())));
        store.with_dense_vectors(snapshot.epoch, current, query.len(), |copy| {
            let mut pending = Vec::new();
            let mut keys = Vec::new();
            for start in (0..current.len()).step_by(256) {
                crate::time::check_request_deadline()?;
                // Acquire missing slots in increasing order across all readers.
                // Reserve output positions now so hits and misses stay interleaved
                // in rowid order regardless of SQLite's result order.
                for i in start..current.len().min(start + 256) {
                    let row = current[i];
                    let entity_id = row.entity_id;
                    if members.is_some_and(|set| !set.contains(&entity_id)) {
                        continue;
                    }
                    let slot = &scores[i];
                    let mut slot = if let Some(slot) = slot.try_lock() {
                        slot
                    } else if let Some(deadline) = crate::time::request_deadline() {
                        let Some(slot) = slot.try_lock_for(deadline.remaining_duration()) else {
                            crate::time::check_request_deadline()?;
                            return Ok(None);
                        };
                        slot
                    } else {
                        slot.lock()
                    };
                    if let Some(score) = *slot {
                        #[cfg(test)]
                        members::REUSED.update(|n| n + 1);
                        out.push((entity_id, score));
                    } else if let Some((data, norms)) = copy {
                        #[cfg(test)]
                        members::DENSE_ROWS.update(|n| n + 1);
                        let offset = i * query.len();
                        let vector = &data[offset..offset + query.len()];
                        members::count_scored(entity_id);
                        let dot = query
                            .iter()
                            .zip(vector)
                            .fold(0.0, |sum, (&x, &y)| sum + f64::from(x) * f64::from(y));
                        let denominator = query_norm * norms[i];
                        let score = if denominator == 0.0 {
                            0.0
                        } else {
                            dot / denominator
                        };
                        *slot = Some(score);
                        out.push((entity_id, score));
                    } else {
                        keys.push(row.rowid);
                        pending.push((out.len(), slot));
                        out.push((entity_id, 0.0));
                    }
                }
                if keys.is_empty() {
                    continue;
                }
                let mut rows =
                    stmt.query([serde_json::to_string(&keys).expect("integer rowids")])?;
                let mut read = 0;
                while let Some(row) = rows.next()? {
                    #[cfg(test)]
                    members::SQL_ROWS.update(|n| n + 1);
                    let (index, slot) = &mut pending[usize::from(row.get::<_, u16>(0)?)];
                    let (entity, score) = &mut out[*index];
                    *score = score_row(row, *entity, query, query_norm)?;
                    **slot = Some(*score);
                    read += 1;
                }
                if read != keys.len() {
                    return Err(rusqlite::Error::QueryReturnedNoRows.into());
                }
                pending.clear();
                keys.clear();
            }
            Ok(Some(out))
        })
    }
}
