//! One shared label snapshot, maintained only from complete committed changes.
use super::LabelIndex;
use super::cache_counters::{self as count, Cleared, Lookup, Warm};
use crate::{
    error::Result,
    namespace,
    store::{Datum, Store},
};
use parking_lot::{Mutex, MutexGuard};
use std::{collections::HashSet, sync::Arc};

pub(crate) type SharedCache = Arc<LabelCache>;

/// The resident snapshot, and the turn to bring it current. Every connection
/// that shares the snapshot shares the turn, so one new generation costs one
/// catch-up however many readers notice it at once.
#[derive(Default)]
pub(crate) struct LabelCache {
    resident: Mutex<Option<CachedLabels>>,
    /// Taken BEFORE `resident`, never while holding it.
    turn: Mutex<()>,
}
impl LabelCache {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Option<CachedLabels>> {
        self.resident.lock()
    }
    fn snapshot(&self) -> Option<(Key, Arc<LabelIndex>)> {
        self.lock()
            .as_ref()
            .map(|c| (c.key.clone(), c.index.clone()))
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Key {
    store: String,
    path: Option<String>,
    tx: i64,
    /// The change-log epoch: a freeze deletes rows without leaving a delta,
    /// and mints a new epoch, so a snapshot never catches up across one.
    epoch: Option<String>,
    attachments: Vec<crate::store::attach::Attachment>,
}
impl Key {
    /// Same store generation, only further along: what a delta can bridge.
    fn behind(&self, now: &Self) -> bool {
        self.tx < now.tx
            && self.store == now.store
            && self.path == now.path
            && self.epoch.is_some()
            && self.epoch == now.epoch
            && self.attachments == now.attachments
    }
    fn of(store: &Store) -> Result<Self> {
        Ok(Self {
            store: store.store_id()?,
            path: store.conn.path().map(|p| {
                std::fs::canonicalize(p)
                    .map_or_else(|_| p.to_string(), |p| p.to_string_lossy().into_owned())
            }),
            tx: store.latest_tx_id()?,
            epoch: store.log_epoch().ok(),
            attachments: store.attachments.clone(),
        })
    }
}
pub(crate) struct CachedLabels {
    key: Key,
    pub(super) index: Arc<LabelIndex>,
}

/// Never trust a process-local invalidation signal instead of the database.
/// Read-only attachments do not certify immutable provider lifetimes, so composed
/// stores always use exact scans instead of caching an uncertified generation.
/// Cold/stale requests use the original exact scan. A cold read-only worker
/// can retain its scan if the generation stayed stable throughout.
pub(super) fn get(store: &Store) -> Result<Arc<LabelIndex>> {
    let why = if !store.resolution_config.cache_labels || !store.attachments.is_empty() {
        *store.resolution_cache.lock() = None;
        Lookup::ScanDisabled
    } else if committed_view(store) {
        let Ok(key) = Key::of(store) else {
            count::lookup(Lookup::ScanKeyError);
            return Ok(Arc::new(LabelIndex::scan(store)?));
        };
        if let Some(resident) = store.resolution_cache.snapshot() {
            if let Some((index, how)) = current(store, resident, key)? {
                count::lookup(how);
                return Ok(index);
            }
            Lookup::ScanUncertified
        } else {
            count::lookup(Lookup::ScanCold);
            let index = Arc::new(LabelIndex::scan(store)?);
            if store.conn.is_autocommit()
                && store.conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false)
                && Key::of(store).is_ok_and(|after| after == key)
            {
                // A warmer or another reader may have published during the scan.
                store
                    .resolution_cache
                    .lock()
                    .get_or_insert_with(|| CachedLabels {
                        key,
                        index: index.clone(),
                    });
            }
            return Ok(index);
        }
    } else {
        Lookup::ScanInTransaction
    };
    count::lookup(why);
    Ok(Arc::new(LabelIndex::scan(store)?))
}

/// True when every main-file read sees committed state only: autocommit, or a
/// caller-pinned read snapshot that has not started writing. Two-phase episode
/// preparation reads inside such a snapshot; refusing the cache there turned
/// every delivery into a full label scan. A pending write still scans.
fn committed_view(store: &Store) -> bool {
    store.conn.is_autocommit()
        || matches!(
            store.conn.transaction_state(Some(rusqlite::MAIN_DB)),
            Ok(rusqlite::TransactionState::None | rusqlite::TransactionState::Read)
        )
}

/// The resident snapshot at this connection's generation: as it is, or caught
/// up from the delta. `None` when the delta cannot certify it.
///
/// Readers of a stale snapshot take turns. The first one catches it up and
/// publishes; the rest then find it current instead of repeating the delta
/// read and the index copy. Freshness never rests on the turn: the generation
/// is read again from the database after the wait, and is what decides.
fn current(
    store: &Store,
    (cached, index): (Key, Arc<LabelIndex>),
    key: Key,
) -> Result<Option<(Arc<LabelIndex>, Lookup)>> {
    if cached == key {
        return Ok(Some((index, Lookup::Hit)));
    }
    if !cached.behind(&key) {
        return Ok(None);
    }
    let _turn = store.resolution_cache.turn.lock();
    let key = Key::of(store).unwrap_or(key);
    // A pinned read snapshot can find the resident already PAST its own
    // generation. It then advances the older snapshot it arrived with.
    let (cached, index) = match store.resolution_cache.snapshot() {
        Some((resident, index)) if resident == key => {
            return Ok(Some((index, Lookup::Hit)));
        }
        Some((resident, index)) if resident.behind(&key) => (resident, index),
        _ => (cached, index),
    };
    Ok(advance(store, &cached, &index, &key)?.map(|index| (index, Lookup::CatchUp)))
}

/// Bring a stale snapshot of the same generation current from the delta and
/// publish it, unless a newer generation was published meanwhile. `None` when
/// the delta cannot certify it (see [`super::cache_delta`]).
fn advance(
    store: &Store,
    cached: &Key,
    index: &Arc<LabelIndex>,
    key: &Key,
) -> Result<Option<Arc<LabelIndex>>> {
    if !cached.behind(key) {
        return Ok(None);
    }
    let Some(index) = super::cache_delta::catch_up(store, index, cached.tx, key.tx)? else {
        return Ok(None);
    };
    let mut cache = store.resolution_cache.lock();
    if cache
        .as_ref()
        .is_none_or(|c| c.key.store != key.store || c.key.tx <= key.tx)
    {
        *cache = Some(CachedLabels {
            key: key.clone(),
            index: index.clone(),
        });
    }
    Ok(Some(index))
}

impl Store {
    /// Warm resolution labels before accepting traffic or from a commit-hint
    /// worker. Returns false if a concurrent write prevents a coherent publish.
    /// A disabled cache or a composed store uses the original per-request scan and
    /// retains no index; read-only mounting does not guarantee provider immutability.
    ///
    /// # Errors
    /// Propagates label-scan/store errors; no write is performed.
    pub fn prepare_resolution_index(&self) -> Result<bool> {
        if !self.resolution_config.cache_labels || !self.attachments.is_empty() {
            *self.resolution_cache.lock() = None;
            return Ok(false);
        }
        if !self.conn.is_autocommit() {
            return Ok(false);
        }
        let key = Key::of(self)?;
        if let Some(resident) = self.resolution_cache.snapshot()
            && current(self, resident, key.clone())?.is_some()
        {
            count::warm(Warm::Current);
            return Ok(true);
        }
        let index = Arc::new(LabelIndex::scan(self)?);
        // A write between generation and scan must not stamp old labels with a
        // new transaction id. A failed publication simply leaves the scan path.
        if Key::of(self)? != key {
            count::warm(Warm::Discarded);
            return Ok(false);
        }
        let mut cache = self.resolution_cache.lock();
        if cache
            .as_ref()
            .is_some_and(|c| c.key.store == key.store && c.key.tx > key.tx)
        {
            count::warm(Warm::Discarded);
            return Ok(false);
        }
        *cache = Some(CachedLabels { key, index });
        count::warm(Warm::Published);
        Ok(true)
    }
}

/// Called after RELEASE and after nested commit hooks. Unknown effects, aliases,
/// topology changes and outer savepoints invalidate instead of guessing.
pub(crate) fn maintain(store: &Store, effective: Option<&[Datum]>, tx: i64) {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::IndexMaintenance);
    if let Err(error) = maintain_checked(store, effective, tx) {
        *store.resolution_cache.lock() = None;
        count::cleared(Cleared::Error);
        eprintln!("resolution label cache invalidated: {error}");
    }
}
fn maintain_checked(store: &Store, effective: Option<&[Datum]>, tx: i64) -> Result<()> {
    if store.resolution_config.cache_labels && !store.conn.is_autocommit() {
        // An outer transaction is still open, so this commit is visible to no
        // other connection yet. The resident snapshot still describes exactly
        // the committed generation it is keyed to, and every reader checks that
        // key against the database before using it. Leave it in place: once the
        // outer transaction commits, the next reader or the warmer catches it up
        // from the delta in milliseconds. Dropping it here sent the next
        // `/resolve` to a full label scan after every such write.
        return Ok(());
    }
    // Capture only the key. Holding an extra Arc here would force a full
    // copy of the entry vector even when no reader is using the snapshot.
    let Some(cached) = store
        .resolution_cache
        .lock()
        .as_ref()
        .map(|c| c.key.clone())
    else {
        return Ok(());
    };
    let key = Key::of(store)?;
    if cached == key {
        return Ok(());
    }
    let clear = |reason| {
        let mut cache = store.resolution_cache.lock();
        if cache.as_ref().is_some_and(|c| c.key == cached) {
            *cache = None;
            count::cleared(reason);
        }
        Ok(())
    };
    let Some(effective) = effective else {
        return clear(Cleared::UnknownEffects);
    };
    if !store.resolution_config.cache_labels || !store.conn.is_autocommit() {
        return clear(Cleared::NotCacheable);
    }
    if !cached.behind(&key) {
        return clear(Cleared::NotPredecessor);
    }
    let same_as = store.lookup_all(&format!("{}sameAs", namespace::OWL))?;
    if effective.iter().any(|d| same_as.contains(&d.attribute)) {
        return clear(Cleared::SameAs);
    }
    // Interleaved commits can leave a gap on either side of this hook.
    // The reader or warmer can certify the entire interval from the log.
    if key.tx != tx {
        return Ok(());
    }
    let before: i64 = store.conn.query_row(
        "SELECT COALESCE(MAX(id),0) FROM transactions WHERE id < ?1",
        [tx],
        |r| r.get(0),
    )?;
    if cached.tx != before {
        return Ok(());
    }
    let labels = store.lookup_all(&format!("{}label", namespace::RDFS))?;
    let affected: HashSet<i64> = effective
        .iter()
        .filter(|d| labels.contains(&d.attribute))
        .map(|d| store.canonical_id(d.entity))
        .collect::<Result<_>>()?;
    let patch = super::cache_delta::read_patch(store, affected, &labels)?;
    let mut cache = store.resolution_cache.lock();
    if let Some(resident) = cache.as_mut()
        && resident.key == cached
    {
        patch.apply(&mut resident.index);
        resident.key = key;
    }
    Ok(())
}

#[cfg(test)]
#[path = "cache_turn_tests.rs"]
mod turn_tests;

#[cfg(test)]
pub(crate) fn resident_generation(store: &Store) -> Option<i64> {
    store.resolution_cache.lock().as_ref().map(|c| c.key.tx)
}

/// The resident snapshot's `(entity, lowercased label)` entries, in order.
#[cfg(all(test, feature = "shacl"))]
pub(crate) fn resident_labels(store: &Store) -> Option<Vec<(i64, String)>> {
    store.resolution_cache.lock().as_ref().map(|c| {
        c.index
            .entries
            .iter()
            .map(|e| (e.entity_id, e.lower.clone()))
            .collect()
    })
}
