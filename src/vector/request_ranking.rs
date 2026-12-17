//! Share current-vector scores across broad shards in one search.
//! Sparse probes never enter this path. Readers retain independent snapshots,
//! so a common path and transaction number alone cannot authorize reuse.
use std::collections::HashSet;
use std::sync::OnceLock;

use parking_lot::Mutex;

use super::current_cache::RowIdentity;
use super::{members, score_row, squared_norm};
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
        // The epoch covers deletes, rowid reuse and embedding/key updates.
        // Appends and expiry can leave it unchanged. Compare the complete
        // current index in rowid order before addressing scores by ordinal.
        Ok(Some(Self {
            store_id,
            epoch,
            query: query.iter().map(|x| x.to_bits()).collect(),
            current: store.current_vector_identities()?,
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
        let mut stmt = store.conn.prepare_cached(
            "SELECT entity_id, embedding FROM vectors WHERE rowid=?1 AND valid_to IS NULL",
        )?;
        let mut out =
            Vec::with_capacity(members.map_or(current.len(), |s| s.len().min(current.len())));
        store.with_dense_vectors(snapshot.epoch, current, query.len(), |copy| {
            for (i, row) in current.iter().enumerate() {
                if i.is_multiple_of(256) {
                    crate::time::check_request_deadline()?;
                }
                if members.is_some_and(|set| !set.contains(&row.entity_id)) {
                    continue;
                }
                // Only overlapping readers can contend, for a single dot.
                let mut slot = if let Some(slot) = scores[i].try_lock() {
                    slot
                } else if let Some(deadline) = crate::time::request_deadline() {
                    let Some(slot) = scores[i].try_lock_for(deadline.remaining_duration()) else {
                        crate::time::check_request_deadline()?;
                        return Ok(None);
                    };
                    slot
                } else {
                    scores[i].lock()
                };
                let score = if let Some(score) = *slot {
                    score
                } else {
                    #[cfg(test)]
                    members::ROWS_VISITED.update(|n| n + 1);
                    let score = if let Some((data, norms)) = copy {
                        members::count_scored(row.entity_id);
                        let start = i * query.len();
                        let vector = &data[start..start + query.len()];
                        let dot = query
                            .iter()
                            .zip(vector)
                            .fold(0.0, |sum, (&x, &y)| sum + f64::from(x) * f64::from(y));
                        let denominator = query_norm * norms[i];
                        if denominator == 0.0 {
                            0.0
                        } else {
                            dot / denominator
                        }
                    } else {
                        let mut rows = stmt.query([row.rowid])?;
                        let record = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                        score_row(record, row.entity_id, query, query_norm)?
                    };
                    *slot = Some(score);
                    score
                };
                out.push((row.entity_id, score));
            }
            Ok(Some(out))
        })
    }
}
