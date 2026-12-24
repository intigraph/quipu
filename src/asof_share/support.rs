//! The as-of cut's supporting pieces: the record form, the read-phase
//! ceilings, disk accounting and the per-graph digest.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use rusqlite::params;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{AbortReason, CutError, Limits, invalid};
use crate::{Result, Store};

/// One cut record in the `/changes` assert form. Fields are declared in
/// alphabetical order, so `serde_json` writes the same canonical line as a
/// `Value` with sorted keys, without building a map per record.
#[derive(Serialize)]
pub(crate) struct AssertRecord<'a> {
    pub(crate) actor: &'a Option<String>,
    pub(crate) attribute: &'a str,
    /// The origin transaction's carried declarations, already scrubbed for
    /// the cut's destination. Omitted when the transaction declared nothing
    /// readable here, which is UNKNOWN, never "declared nothing".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) declared: Option<&'a BTreeMap<String, String>>,
    pub(crate) entity: &'a str,
    pub(crate) graph: &'a str,
    pub(crate) op: &'static str,
    pub(crate) source: &'a Option<String>,
    pub(crate) timestamp: &'a Option<String>,
    pub(crate) tx: i64,
    pub(crate) valid_from: &'a str,
    pub(crate) valid_to: &'a Option<String>,
    pub(crate) value: &'a serde_json::Value,
}

/// Whether this store has the declarations table (every store from `INIT_SQL`
/// does; an older one may not).
pub(super) fn has_declarations(store: &Store) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master \
         WHERE type = 'table' AND name = 'transaction_declarations')",
        [],
        |row| row.get(0),
    )?)
}

/// One transaction's declarations, scrubbed for `destination` through the
/// shared field rule before anything is serialized. `None` when it has no row.
pub(super) fn carried_declarations(
    stmt: &mut rusqlite::Statement<'_>,
    tx: i64,
    destination: &crate::share_scrub::ShareDestination,
) -> Result<Option<BTreeMap<String, String>>> {
    use rusqlite::OptionalExtension as _;
    let Some(text) = stmt
        .query_row(params![tx], |row| row.get::<_, String>(0))
        .optional()?
    else {
        return Ok(None);
    };
    let mut declared: BTreeMap<String, String> = serde_json::from_str(&text)
        .map_err(|e| crate::Error::Serialization(format!("tx {tx} declarations: {e}")))?;
    crate::share_scrub::scrub_declarations(destination, &mut declared);
    Ok(Some(declared))
}

/// A transaction's `timestamp`, `actor` and `source`.
pub(super) type TxMeta = (Option<String>, Option<String>, Option<String>);

/// VM steps between two ceiling checks inside SQLite.
pub(super) const PROGRESS_STRIDE: i32 = 1000;

/// When a cut's snapshot was pinned, and the WAL's length then. Both ceilings
/// count from here. Take it before the snapshot begins, so that no part of the
/// pinned interval is left out.
#[derive(Debug, Clone)]
pub(crate) struct PinnedSince {
    at: Instant,
    wal: Option<PathBuf>,
    wal_start: u64,
}

impl PinnedSince {
    pub(crate) fn now(store: &Store) -> Result<Self> {
        let at = Instant::now();
        let wal = wal_path(store)?;
        let wal_start = wal_len(wal.as_deref());
        Ok(Self { at, wal, wal_start })
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.at.elapsed()
    }

    fn wal_growth(&self) -> u64 {
        wal_len(self.wal.as_deref()).saturating_sub(self.wal_start)
    }

    pub(super) fn check(&self, limits: &Limits) -> std::result::Result<(), CutError> {
        if self.elapsed() > limits.read_timeout {
            return Err(CutError::Aborted(AbortReason::TimeCeiling));
        }
        if self.wal_growth() > limits.wal_growth_max_bytes {
            return Err(CutError::Aborted(AbortReason::WalCeiling));
        }
        Ok(())
    }
}

/// The read phase's ceilings, installed as the connection's progress handler
/// for as long as the cut reads, and removed on drop.
pub(crate) struct ReadPhaseGuard<'s> {
    store: &'s Store,
}

impl<'s> ReadPhaseGuard<'s> {
    pub(crate) fn install(
        store: &'s Store,
        since: &PinnedSince,
        limits: &Limits,
        interrupted: Arc<AtomicU8>,
    ) -> Result<Self> {
        let (timeout, wal_max) = (limits.read_timeout, limits.wal_growth_max_bytes);
        // The WAL is a file stat: at most once a second, not every stride.
        let since = since.clone();
        let mut wal_checked = since.at;
        store.conn.progress_handler(
            PROGRESS_STRIDE,
            Some(move || {
                if since.elapsed() > timeout {
                    interrupted.store(1, Ordering::Release);
                    return true;
                }
                if wal_checked.elapsed() >= Duration::from_secs(1) {
                    wal_checked = Instant::now();
                    if since.wal_growth() > wal_max {
                        interrupted.store(2, Ordering::Release);
                        return true;
                    }
                }
                false
            }),
        )?;
        Ok(Self { store })
    }
}

/// Which ceiling interrupted a SQLite step, as [`ReadPhaseGuard`] recorded it.
pub(super) fn ceiling_hit(interrupted: &AtomicU8) -> Option<AbortReason> {
    match interrupted.load(Ordering::Acquire) {
        1 => Some(AbortReason::TimeCeiling),
        2 => Some(AbortReason::WalCeiling),
        _ => None,
    }
}

impl Drop for ReadPhaseGuard<'_> {
    fn drop(&mut self) {
        let _ = self.store.conn.progress_handler(0, None::<fn() -> bool>);
    }
}

/// A frozen graph's mounted pack, as the registry records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FrozenPack {
    pub(super) alias: String,
    pub(super) path: String,
    pub(super) content_hash: String,
    pub(super) frozen_at: String,
}

/// The mounted (not thawed) pack of frozen graph `iri`, if it is frozen. A
/// store that never froze anything has no registry table.
pub(super) fn frozen_pack(store: &Store, iri: &str) -> Result<Option<FrozenPack>> {
    use rusqlite::OptionalExtension as _;
    let registry: bool = store.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.sqlite_master \
                        WHERE type = 'table' AND name = 'frozen_packs')",
        [],
        |r| r.get(0),
    )?;
    if !registry {
        return Ok(None);
    }
    Ok(store
        .conn
        .query_row(
            "SELECT alias, path, content_hash, frozen_at FROM main.frozen_packs \
             WHERE graph_iri = ?1 AND thawed_at IS NULL ORDER BY id DESC LIMIT 1",
            params![iri],
            |r| {
                Ok(FrozenPack {
                    alias: r.get(0)?,
                    path: r.get(1)?,
                    content_hash: r.get(2)?,
                    frozen_at: r.get(3)?,
                })
            },
        )
        .optional()?)
}

pub(super) fn sorted_unique(
    iris: &[String],
    field: &str,
) -> std::result::Result<Vec<String>, CutError> {
    let set: BTreeSet<&String> = iris.iter().collect();
    if set.len() != iris.len() {
        return Err(invalid(format!("duplicate graph in {field}")));
    }
    Ok(set.into_iter().cloned().collect())
}

/// The main database's WAL file, or `None` for an in-memory store.
fn wal_path(store: &Store) -> Result<Option<PathBuf>> {
    let file: String = store.conn.query_row(
        "SELECT file FROM pragma_database_list WHERE name = 'main'",
        [],
        |r| r.get(0),
    )?;
    Ok((!file.is_empty()).then(|| PathBuf::from(format!("{file}-wal"))))
}

fn wal_len(wal: Option<&Path>) -> u64 {
    wal.and_then(|path| std::fs::metadata(path).ok())
        .map_or(0, |meta| meta.len())
}

/// Every byte under the spool directory: finished spools still being sent,
/// a partial spool and sorted digest runs.
fn spool_usage(dir: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            total += spool_usage(&entry.path())?;
        } else {
            total += meta.len();
        }
    }
    Ok(total)
}

/// Free bytes on the filesystem holding `dir`, for an unprivileged writer.
#[cfg(unix)]
fn free_bytes(dir: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(dir).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

#[cfg(not(unix))]
fn free_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// A cut's disk allowance, fixed before its snapshot is pinned: what the quota
/// leaves after every spool, run and cache already in the directory, and never
/// more than the free disk above the floor. One read phase runs at a time, so
/// no other cut is drawing on it. Parts and sorted runs are charged against it
/// BEFORE they are written. With no allowance the cut is refused here and
/// never pins the WAL.
pub(super) fn spool_allowance(
    spool_dir: &Path,
    limits: &Limits,
) -> std::result::Result<u64, CutError> {
    std::fs::create_dir_all(spool_dir)?;
    let allowance = limits
        .spool_quota_bytes
        .saturating_sub(spool_usage(spool_dir)?)
        .min(free_bytes(spool_dir).map_or(u64::MAX, |free| {
            free.saturating_sub(limits.disk_floor_bytes)
        }));
    if allowance == 0 {
        return Err(CutError::Aborted(AbortReason::SpoolQuota));
    }
    Ok(allowance)
}

/// The applier's per-graph share digest (`applier::share_graph_digest`):
/// SHA-256 over the graph's canonical record lines, sorted, joined by `\n`.
///
/// The applier sorts in memory. A producer cutting millions of records cannot,
/// so each graph's lines are held in a run. When all graphs' runs together
/// pass [`Limits::digest_run_bytes`], the largest is sorted and spilled to a
/// temporary directory beside the spool; at the end the runs are merged into
/// the hash. The bytes hashed are the same.
pub(super) struct GraphDigest {
    dir: tempfile::TempDir,
    run: Vec<String>,
    run_len: usize,
    runs: Vec<PathBuf>,
}

impl GraphDigest {
    pub(super) fn new(spool_dir: &Path) -> std::io::Result<Self> {
        Ok(Self {
            dir: tempfile::Builder::new()
                .prefix("digest-runs-")
                .tempdir_in(spool_dir)?,
            run: Vec::new(),
            run_len: 0,
            runs: Vec::new(),
        })
    }

    /// Hold one line in the current run; the caller decides when to spill.
    pub(super) fn push(&mut self, line: String) {
        self.run_len += line.len();
        self.run.push(line);
    }

    /// Bytes held in memory, not yet spilled.
    pub(super) fn pending(&self) -> usize {
        self.run_len
    }

    /// Sort the run and write it to disk. Its exact size (every line plus its
    /// newline) is passed to `charge` FIRST: a refused charge writes nothing,
    /// so a run never takes the spool past its allowance.
    pub(super) fn spill<E: From<std::io::Error>>(
        &mut self,
        charge: impl FnOnce(u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        charge((self.run_len + self.run.len()) as u64)?;
        self.run.sort_unstable();
        let path = self.dir.path().join(format!("run-{}", self.runs.len()));
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        for line in self.run.drain(..) {
            file.write_all(line.as_bytes())?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
        self.runs.push(path);
        self.run_len = 0;
        Ok(())
    }

    /// Lowercase hex of the digest. The run directory is removed on drop.
    /// A residual run still in memory beside spilled runs is spilled before
    /// the merge, and is charged through `charge` before it is written.
    pub(super) fn finish<E: From<std::io::Error>>(
        mut self,
        charge: impl FnOnce(u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<String, E> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        use std::io::BufRead;
        let mut hasher = Sha256::new();
        let mut first = true;
        let mut emit = |line: &str| {
            if !first {
                hasher.update(b"\n");
            }
            first = false;
            hasher.update(line.as_bytes());
        };
        if self.runs.is_empty() {
            self.run.sort_unstable();
            for line in &self.run {
                emit(line);
            }
        } else {
            if !self.run.is_empty() {
                self.spill(charge)?;
            }
            let mut readers = self
                .runs
                .iter()
                .map(|path| std::fs::File::open(path).map(|f| std::io::BufReader::new(f).lines()))
                .collect::<std::io::Result<Vec<_>>>()?;
            let mut heap = BinaryHeap::new();
            for (index, reader) in readers.iter_mut().enumerate() {
                if let Some(line) = reader.next().transpose()? {
                    heap.push(Reverse((line, index)));
                }
            }
            while let Some(Reverse((line, index))) = heap.pop() {
                emit(&line);
                if let Some(next) = readers[index].next().transpose()? {
                    heap.push(Reverse((next, index)));
                }
            }
        }
        Ok(hex::encode(hasher.finalize()))
    }
}

/// The shape sets in force at `tx`, in the share's encoding.
pub(crate) fn shapes_hash(store: &Store, tx: i64) -> Result<String> {
    let sets = store.list_shapes_as_of(&crate::store::AsOf {
        tx: Some(tx),
        valid_at: None,
    })?;
    let sets: BTreeMap<&str, &str> = sets
        .iter()
        .map(|(name, turtle, _)| (name.as_str(), turtle.as_str()))
        .collect();
    let mut out = String::new();
    for (name, turtle) in sets {
        out.push_str(&format!("# --- {name} ---\n{}\n", turtle.trim_end()));
    }
    Ok(crate::share::sha256(out.as_bytes()))
}

/// The main transaction that froze graph `g`: the live
/// `lifecycleState "frozen"` fact the freeze asserted in the graph-metadata
/// graph. A pack keeps no main transaction ids (its own are numbered from 1),
/// so this is the only main-ordered point a frozen graph's rows can carry.
pub(super) fn freeze_tx(store: &Store, g: i64) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension as _;
    let (Some(meta), Some(state)) = (
        store.lookup(crate::namespace::META_GRAPH_IRI)?,
        store.lookup(crate::namespace::QUIPU_LIFECYCLE_STATE)?,
    ) else {
        return Ok(None);
    };
    let frozen = crate::types::Value::Str("frozen".into()).to_bytes();
    Ok(store
        .conn
        .query_row(
            "SELECT MAX(tx) FROM main.facts \
             WHERE g = ?1 AND e = ?2 AND a = ?3 AND v = ?4 AND op = 1 AND retracted_tx IS NULL",
            params![meta, g, state, frozen],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten())
}

/// A scoped frozen graph and the freeze transaction its records carry. A pack
/// orders nothing against main, so a watermark before the freeze cannot say
/// which of its rows existed then: refused.
pub(super) fn frozen_member(
    store: &Store,
    iri: &str,
    graph: i64,
    pack: FrozenPack,
    watermark_tx: i64,
) -> std::result::Result<(String, i64, FrozenPack, i64), CutError> {
    let freeze_tx = freeze_tx(store, graph)?
        .ok_or_else(|| invalid(format!("frozen graph has no freeze record: {iri}")))?;
    if watermark_tx < freeze_tx {
        return Err(invalid(format!(
            "as-of tx {watermark_tx} predates the freeze of {iri} at tx {freeze_tx}; \
             a frozen graph's earlier state cannot be cut"
        )));
    }
    Ok((iri.to_string(), graph, pack, freeze_tx))
}

/// One pass of a cut over one fact table.
pub(super) struct Scan<'a> {
    pub(super) sql: String,
    /// Set when the pass reads a frozen graph from its pack.
    pub(super) frozen: Option<FrozenScan<'a>>,
}

/// A frozen graph's pass: its IRI and main id, the pack alias, and the main
/// transaction `freeze_tx` that froze it, which every one of its records carries.
pub(super) struct FrozenScan<'a> {
    pub(super) iri: &'a str,
    pub(super) g: i64,
    pub(super) alias: &'a str,
    pub(super) freeze_tx: i64,
}

/// Main's rows for every selected graph that is not frozen, then each frozen
/// graph from its own pack. A pack scan reports the graph's main id as `g`, so
/// both feed the same digests. Aliases are validated identifiers.
///
/// A pack's rows are selected by STATE, not by transaction: its transaction
/// ids are file-local and cannot be compared with the watermark. That is sound
/// because the cut refuses a watermark before the freeze, and a frozen graph
/// refuses writes, so its state at any later watermark is its state at the freeze.
pub(super) fn scan_plan<'a>(
    selected: &[(String, i64)],
    frozen: &'a [(String, i64, FrozenPack, i64)],
) -> Vec<Scan<'a>> {
    let frozen_ids: Vec<i64> = frozen.iter().map(|(_, g, ..)| *g).collect();
    let main_ids: Vec<String> = selected
        .iter()
        .filter(|(_, g)| !frozen_ids.contains(g))
        .map(|(_, g)| g.to_string())
        .collect();
    let mut scans = Vec::new();
    if !main_ids.is_empty() {
        scans.push(Scan {
            sql: format!(
                "SELECT g, e, a, v, tx, valid_from, \
                        CASE WHEN retracted_tx IS NULL THEN valid_to END \
                 FROM main.facts NOT INDEXED \
                 WHERE g IN ({}) \
                   AND op = 1 AND tx <= ?1 AND (retracted_tx IS NULL OR retracted_tx > ?1) \
                 ORDER BY rowid",
                main_ids.join(",")
            ),
            frozen: None,
        });
    }
    for (iri, g, pack, freeze_tx) in frozen {
        let alias = &pack.alias;
        scans.push(Scan {
            sql: format!(
                "SELECT ?2, e, a, v, tx, valid_from, valid_to \
                 FROM {alias}.facts NOT INDEXED \
                 WHERE g = (SELECT id FROM {alias}.terms WHERE iri = ?1) \
                   AND op = 1 AND retracted_tx IS NULL \
                 ORDER BY rowid"
            ),
            frozen: Some(FrozenScan {
                iri,
                g: *g,
                alias,
                freeze_tx: *freeze_tx,
            }),
        });
    }
    scans
}
