//! One full vector ranking for all graphs of a request.
//!
//! A search over several graphs runs one reader per graph. Every reader whose
//! graph owns a large part of the store ranks EVERY stored vector and then
//! walks that ranking, keeping its own graph's entities. The ranking depends
//! on the query and the snapshot, not on the graph, so several graphs repeated
//! the same row check, scan, scoring and sort at the same moment, on the same
//! cores.
//!
//! Readers proven to hold one snapshot share one ranking. The first computes
//! it, the others wait for it within the request budget, and each walks it
//! with its own graph filter, so rows, scores and order do not change. A
//! reader of a smaller graph scores only its members' rows, and moves to the
//! ranking if that is finished first (see `members`). If a commit lands while
//! the request runs, the readers that start after it share a new ranking. A
//! ranking lives no longer than the request. It takes 16 bytes per ranked
//! vector once, where each reader held its own before.
use std::sync::{Arc, Mutex};

use super::compact;
use crate::search_trace::{Phase, phase};
use crate::snapshot_pin::{PerState, SnapshotPin, acquire};
use crate::{Result, Store};

/// `(entity_id, score)` for every vector in scope, best first.
pub(super) type Ranking = Arc<Vec<(i64, f64)>>;

#[derive(PartialEq)]
struct Key {
    query: Vec<u32>,
    valid_at: Option<String>,
    compact: bool,
}

impl Key {
    fn new(query: &[f32], valid_at: Option<&str>, compact: bool) -> Self {
        Self {
            query: query.iter().map(|x| x.to_bits()).collect(),
            valid_at: valid_at.map(str::to_owned),
            compact,
        }
    }
}

/// The rankings of one request, one per committed state.
pub(crate) struct Rankings(PerState<SharedRanking>);

/// What the readers of one committed state share.
#[derive(Default)]
pub(crate) struct SharedRanking {
    done: Mutex<Option<(Key, Ranking)>>,
}

/// Detaches the reader when its search ends, however it ends.
pub(crate) struct Attachment<'a>(&'a Store);

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        self.0.vector_ranking.take();
    }
}

impl Rankings {
    pub(crate) fn new(pin: Arc<SnapshotPin>) -> Arc<Self> {
        Arc::new(Self(PerState::new(pin)))
    }

    /// The store's version now. Read it before a reader opens its snapshot.
    #[cfg(test)]
    pub(crate) fn version(&self) -> Option<i64> {
        self.0.version()
    }

    /// Share with `reader` only if its snapshot is the state at `version`.
    pub(crate) fn attach<'a>(&self, reader: &'a Store, version: i64) -> Option<Attachment<'a>> {
        if reader.vector_ranking.borrow().is_some() {
            return None;
        }
        let shared = self.0.get(reader, version, SharedRanking::default)?;
        reader.vector_ranking.replace(Some(shared));
        Some(Attachment(reader))
    }
}

impl SharedRanking {
    /// Whether the ranking for `key` is finished. Never waits.
    fn ready(&self, key: &Key) -> bool {
        self.done
            .try_lock()
            .is_ok_and(|slot| slot.as_ref().is_some_and(|(done, _)| done == key))
    }

    /// The finished ranking for `key`, or `compute`'s, kept for the others. A
    /// failed computation keeps nothing, so the next reader reports its own.
    fn get(&self, key: Key, compute: impl FnOnce() -> Result<Ranking>) -> Result<Ranking> {
        let wait = phase(Phase::Scan);
        let slot = acquire(&self.done)?;
        drop(wait);
        let Some(mut slot) = slot else {
            return compute();
        };
        if let Some((done, ranking)) = slot.as_ref() {
            if *done == key {
                return Ok(Arc::clone(ranking));
            }
            drop(slot);
            return compute();
        }
        let ranking = compute()?;
        *slot = Some((key, Arc::clone(&ranking)));
        Ok(ranking)
    }
}

/// Asks whether this request already ranked every current vector.
pub(super) struct Probe(Arc<SharedRanking>, Key);

impl Probe {
    pub(super) fn ready(&self) -> bool {
        self.0.ready(&self.1)
    }
}

impl Store {
    /// A probe for the current ranking against `query`, or `None` when this
    /// reader shares nothing.
    pub(super) fn shared_ranking_probe(&self, query: &[f32]) -> Result<Option<Probe>> {
        let Some(shared) = self.vector_ranking.borrow().clone() else {
            return Ok(None);
        };
        let key = Key::new(query, None, self.compact_vectors_active()?);
        Ok(Some(Probe(shared, key)))
    }

    /// Every current (or `valid_at`) vector ranked against `query`, shared
    /// with the other graphs of this request where that is proven safe.
    pub(super) fn vector_ranking(&self, query: &[f32], valid_at: Option<&str>) -> Result<Ranking> {
        // Opt-in compact mirror of the current rows (see `compact`); a temporal
        // search, or a store without a complete mirror, reads `vectors`.
        let compact = valid_at.is_none() && self.compact_vectors_active()?;
        let shared = self.vector_ranking.borrow().clone();
        let Some(shared) = shared else {
            return self.rank_vectors(query, valid_at, compact);
        };
        let key = Key::new(query, valid_at, compact);
        shared.get(key, || self.rank_vectors(query, valid_at, compact))
    }

    fn rank_vectors(
        &self,
        query: &[f32],
        valid_at: Option<&str>,
        compact: bool,
    ) -> Result<Ranking> {
        #[cfg(test)]
        counts::record(self.conn.path().unwrap_or_default());
        let sql = if valid_at.is_some() {
            "SELECT entity_id, embedding FROM vectors \
             WHERE valid_from <= ?1 AND (valid_to IS NULL OR valid_to > ?1)"
        } else {
            compact::current_sql(compact)
        };
        let scan_trace = phase(Phase::Scan);
        let cached = match valid_at {
            None => self.cached_current_scores(query)?,
            Some(_) => None,
        };
        let mut scored = match cached {
            Some(scored) => scored,
            None => self.score_vector_rows(sql, query, valid_at)?,
        };
        drop(scan_trace);
        crate::time::check_request_deadline()?;
        let _sort_trace = phase(Phase::Sort);
        order(&mut scored, compact);
        Ok(Arc::new(scored))
    }
}

/// Best first. Equal scores keep their scan order, or take the compact
/// mirror's entity order when it is in use.
pub(super) fn order(scored: &mut [(i64, f64)], compact: bool) {
    if compact {
        compact::rank(scored);
    } else {
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    }
}

/// Full rankings computed per database, across reader threads.
#[cfg(test)]
pub(crate) mod counts {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    static COUNTS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);
    pub(crate) fn reset(path: &str) {
        COUNTS.lock().unwrap().insert(path.to_owned(), 0);
    }
    pub(super) fn record(path: &str) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            *count += 1;
        }
    }
    pub(crate) fn finish(path: &str) -> usize {
        COUNTS.lock().unwrap().remove(path).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Deadline, set_request_deadline};

    fn key() -> Key {
        Key {
            query: vec![1],
            valid_at: None,
            compact: false,
        }
    }

    #[test]
    fn a_failed_ranking_is_not_kept_and_a_late_reader_stops_waiting() {
        let shared = SharedRanking::default();
        let failed = shared.get(key(), || Err(crate::Error::Store("scan failed".into())));
        assert!(failed.is_err());
        let ranking = shared.get(key(), || Ok(Arc::new(vec![(7, 0.5)]))).unwrap();
        assert_eq!(*ranking, [(7, 0.5)]);
        assert_eq!(*shared.get(key(), || unreachable!()).unwrap(), [(7, 0.5)]);

        let held = shared.done.lock().unwrap();
        // No budget: never wait on another reader, rank independently.
        let own = shared.get(key(), || Ok(Arc::new(vec![(8, 0.1)]))).unwrap();
        assert_eq!(*own, [(8, 0.1)]);
        // A budget that ends while waiting stops the search without a scan.
        let _deadline = set_request_deadline(Some(Deadline::after_millis(5)));
        assert!(shared.get(key(), || unreachable!()).is_err());
        drop(held);
    }
}
