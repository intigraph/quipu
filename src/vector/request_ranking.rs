//! Share current-vector scores across broad shards in one search.
//! Sparse probes never enter this path. Readers retain independent snapshots,
//! so a common path and transaction number alone cannot authorize reuse.
use std::collections::HashSet;
use std::sync::OnceLock;

use parking_lot::Mutex;

use super::{members, score_row, squared_norm};
use crate::{Result, Store};

#[derive(PartialEq)]
struct Snapshot {
    store_id: String,
    epoch: (i64, i64),
    query: Vec<u32>,
    current: Vec<i64>,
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
        // The validity index already orders current rowids. Avoid fetching
        // owner keys, hashing timestamps and sorting on every cold reader.
        let mut stmt = store
            .conn
            .prepare_cached("SELECT rowid FROM vectors WHERE valid_to IS NULL ORDER BY rowid")?;
        let mut rows = stmt.query([])?;
        let mut current = Vec::new();
        while let Some(row) = rows.next()? {
            if current.len().is_multiple_of(4096) {
                crate::time::check_request_deadline()?;
            }
            current.push(row.get(0)?);
        }
        Ok(Some(Self {
            store_id,
            epoch,
            query: query.iter().map(|x| x.to_bits()).collect(),
            current,
        }))
    }
}

enum Embedding<'a> {
    Sql(&'a rusqlite::Row<'a>),
    Dense(&'a [f32], f64),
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
            "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL ORDER BY rowid",
        )?;
        let mut out =
            Vec::with_capacity(members.map_or(current.len(), |s| s.len().min(current.len())));
        store.with_dense_vectors(snapshot.epoch, current, query.len(), |copy| {
            // This cursor and the rowid list use the same pinned transaction
            // and order. Advance once per ordinal, even on a shared hit.
            let mut rows = if copy.is_none() {
                Some(stmt.query([])?)
            } else {
                None
            };
            for (i, slot) in scores.iter().enumerate() {
                if i.is_multiple_of(256) {
                    crate::time::check_request_deadline()?;
                }
                let (entity_id, embedding) = if let Some((owners, data, norms)) = copy {
                    let start = i * query.len();
                    let vector = &data[start..start + query.len()];
                    (owners[i].entity_id, Embedding::Dense(vector, norms[i]))
                } else {
                    let row = rows
                        .as_mut()
                        .expect("SQL cursor")
                        .next()?
                        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                    (row.get(0)?, Embedding::Sql(row))
                };
                if members.is_some_and(|set| !set.contains(&entity_id)) {
                    continue;
                }
                // Only overlapping readers can contend, for a single dot.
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
                let score = if let Some(score) = *slot {
                    score
                } else {
                    #[cfg(test)]
                    members::ROWS_VISITED.update(|n| n + 1);
                    let score = match embedding {
                        Embedding::Sql(row) => score_row(row, entity_id, query, query_norm)?,
                        Embedding::Dense(vector, norm) => {
                            members::count_scored(entity_id);
                            let dot = query
                                .iter()
                                .zip(vector)
                                .fold(0.0, |sum, (&x, &y)| sum + f64::from(x) * f64::from(y));
                            let denominator = query_norm * norm;
                            if denominator == 0.0 {
                                0.0
                            } else {
                                dot / denominator
                            }
                        }
                    };
                    *slot = Some(score);
                    score
                };
                out.push((entity_id, score));
            }
            Ok(Some(out))
        })
    }
}
