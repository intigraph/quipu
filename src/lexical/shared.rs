//! One rank cursor per compatible set of pinned readers.
//!
//! Only readers of one committed state share a cursor. If a commit lands while
//! the request runs, the readers that start after it share a new one.

use crate::snapshot_pin::{PerState, SnapshotPin, acquire};
use crate::{Result, Store};
use rusqlite::Connection;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(super) struct Winner<T = ()> {
    pub evidence: T,
    pub entity_id: i64,
    // Results from different graphs stay distinct even for one entity IRI.
    pub graph_id: i64,
    pub score: f64,
    // Negative FTS rowids identify canonical documents. Only tie-breaking
    // uses the unsigned fact identity.
    pub rowid: i64,
}

pub(super) type Hits<T = ()> = BTreeMap<i64, Vec<Winner<T>>>;

#[derive(PartialEq)]
pub(super) struct Key {
    pub canonical: bool,
    // The assertions that selected fields admit, or None for every field.
    pub predicates: Option<Vec<&'static str>>,
    pub expr: String,
    pub limit: usize,
    pub max: usize,
}

type Selection = (Option<String>, Option<super::KeywordBound>);

struct RankSelection {
    expr: String,
    max: usize,
    result: Selection,
}

/// The rank cursors of one request, one per committed state.
pub(crate) struct Batches {
    states: PerState<Batch>,
    graphs: Vec<i64>,
}

/// What the readers of one committed state share.
pub(crate) struct Batch {
    selection: Mutex<Option<RankSelection>>,
    graphs: Vec<i64>,
    completed: Mutex<Option<(Key, Hits)>>,
}

pub(crate) struct Attachment<'a>(&'a Store);

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        self.0.rank_batch.take();
    }
}

impl Batches {
    #[cfg(test)]
    pub(crate) fn start(path: &str, graphs: &[i64]) -> Option<Arc<Self>> {
        if graphs.len() < 2 {
            return None;
        }
        Some(Self::new(SnapshotPin::start(path)?, graphs))
    }

    pub(crate) fn new(pin: Arc<SnapshotPin>, graphs: &[i64]) -> Arc<Self> {
        Arc::new(Self {
            states: PerState::new(pin),
            graphs: graphs.to_vec(),
        })
    }

    /// The store's version now. Read it before a reader opens its snapshot.
    #[cfg(test)]
    pub(crate) fn version(&self) -> Option<i64> {
        self.states.version()
    }

    /// Share with `reader` only if its snapshot is the state at `version`.
    pub(crate) fn attach<'a>(&self, reader: &'a Store, version: i64) -> Option<Attachment<'a>> {
        if reader.rank_batch.borrow().is_some() {
            return None;
        }
        let batch = self
            .states
            .get(reader, version, || Batch::new(&self.graphs))?;
        reader.rank_batch.replace(Some(batch));
        Some(Attachment(reader))
    }
}

impl Batch {
    fn new(graphs: &[i64]) -> Self {
        Self {
            graphs: graphs.to_vec(),
            selection: Mutex::new(None),
            completed: Mutex::new(None),
        }
    }

    // Both FTS counts are global to the pinned snapshot. Share even
    // a refusal to rank, but never reuse it for another expression or cap.
    pub(super) fn select(&self, conn: &Connection, expr: String, max: usize) -> Result<Selection> {
        let Some(mut slot) = acquire(&self.selection)? else {
            return super::rank_bound::select(conn, expr, max);
        };
        if let Some(previous) = slot.as_ref() {
            if previous.expr == expr && previous.max == max {
                return Ok(previous.result.clone());
            }
            drop(slot);
            return super::rank_bound::select(conn, expr, max);
        }
        let result = super::rank_bound::select(conn, expr.clone(), max)?;
        *slot = Some(RankSelection {
            expr,
            max,
            result: result.clone(),
        });
        Ok(result)
    }

    pub(super) fn take(
        &self,
        key: Key,
        graph: i64,
        scan: impl FnOnce(&[i64]) -> Result<Hits>,
    ) -> Result<Option<Vec<Winner>>> {
        if !self.graphs.contains(&graph) {
            return Ok(None);
        }
        let Some(mut slot) = acquire(&self.completed)? else {
            return Ok(None);
        };
        if let Some((previous, hits)) = slot.as_mut() {
            if *previous != key {
                return Ok(None);
            }
            return Ok(hits.remove(&graph));
        }
        let Ok(mut hits) = scan(&self.graphs) else {
            crate::time::check_request_deadline()?;
            return Ok(None);
        };
        let mine = hits.remove(&graph);
        *slot = Some((key, hits));
        Ok(mine)
    }
}

#[cfg(test)]
#[path = "shared/gate.rs"]
pub(crate) mod gate;

#[cfg(test)]
pub(crate) mod counts {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    static COUNTS: LazyLock<Mutex<HashMap<String, [usize; 2]>>> = LazyLock::new(Default::default);
    pub(crate) fn reset(path: &str) {
        COUNTS.lock().unwrap().insert(path.to_owned(), [0; 2]);
    }
    pub(crate) fn record(path: &str, split: bool) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            count[usize::from(split)] += 1;
        }
    }
    pub(crate) fn finish(path: &str) -> [usize; 2] {
        COUNTS.lock().unwrap().remove(path).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contention_is_bounded_and_scan_errors_allow_independent_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rank.db");
        let path = path.to_str().unwrap();
        let _writer = Connection::open(path).unwrap();
        assert!(Batches::start(path, &[]).is_none());
        let batch = Batch::new(&[0, 1]);
        let key = || Key {
            canonical: true,
            predicates: None,
            expr: "needle".into(),
            limit: 1,
            max: 0,
        };
        let held = batch.completed.lock().unwrap();
        assert!(batch.take(key(), 0, |_| unreachable!()).unwrap().is_none());
        {
            let _deadline =
                crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(5)));
            assert!(batch.take(key(), 0, |_| unreachable!()).is_err());
        }
        drop(held);
        assert!(
            batch
                .take(key(), 0, |_| Err(crate::Error::Store("scan failed".into())))
                .unwrap()
                .is_none()
        );
        assert!(
            batch
                .take(key(), 1, |_| Ok(Hits::from([(1, Vec::new())])))
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn shared_bound_counts_once_and_keys_on_expression_and_ceiling() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rank.db");
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE lexical_fts USING fts5(label,type_names);
        INSERT INTO lexical_fts(label) VALUES ('needle'),('needle');",
        )
        .unwrap();
        let batch = Batch::new(&[0, 1]);
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "lexical_fts",
                    ..
                }
            ) {
                observed.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();
        let select = |expr: &str, max| batch.select(&conn, expr.into(), max).unwrap();
        let refused = select("needle", 1);
        assert!(refused.0.is_none());
        let first = reads.load(Ordering::Relaxed);
        assert!(first > 0);
        assert_eq!(select("needle", 1), refused);
        assert_eq!(reads.load(Ordering::Relaxed), first);
        assert_eq!(select("needle", 2), (Some("needle".into()), None));
        assert_eq!(select("other", 1), (Some("other".into()), None));
    }
}
