//! Share one current-vector ranking across broad shards in one search.
//! Sparse probes never enter this path. Readers retain independent snapshots,
//! so a common path and transaction number alone cannot authorize reuse.
use std::sync::{Arc, OnceLock};

use crate::{Result, Store};

type Scores = Arc<Vec<(i64, f64)>>;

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
    scores: parking_lot::Mutex<Option<Scores>>,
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
        // Appends and valid_to changes can leave it unchanged. Compare the
        // exact current rowids from the covering validity index as well.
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

impl RequestRanking {
    pub(super) fn rank(
        &self,
        store: &Store,
        query: &[f32],
        compute: impl FnOnce() -> Result<Vec<(i64, f64)>>,
    ) -> Result<Scores> {
        let scan = crate::search_trace::phase(crate::search_trace::Phase::Scan);
        let snapshot = Snapshot::read(store, query);
        drop(scan);
        let Ok(Some(snapshot)) = snapshot else {
            crate::time::check_request_deadline()?;
            return compute().map(Arc::new);
        };
        if let Err(other) = self.snapshot.set(snapshot)
            && self.snapshot.get() != Some(&other)
        {
            return compute().map(Arc::new);
        }
        // Only the first successful ranking is shared. A failed scan
        // releases the slot so siblings can try their own connection.
        let mut slot = if let Some(deadline) = crate::time::request_deadline() {
            let Some(slot) = self.scores.try_lock_for(deadline.remaining_duration()) else {
                crate::time::check_request_deadline()?;
                return compute().map(Arc::new);
            };
            slot
        } else {
            self.scores.lock()
        };
        crate::time::check_request_deadline()?;
        if let Some(scores) = slot.as_ref() {
            return Ok(scores.clone());
        }
        let scores = Arc::new(compute()?);
        *slot = Some(scores.clone());
        Ok(scores)
    }
}
