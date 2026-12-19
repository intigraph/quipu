//! Deep-freeze bulk copy: a graph's full history into the scratch build file.
//!
//! Split from [`super::freeze_io`] for the file-size ratchet. The rows, their
//! order and the terms they intern are exactly what a row-at-a-time copy
//! writes; only the write cost changes:
//!
//! - **Batched commits.** The build file is scratch — the seal step copies it
//!   with `VACUUM INTO` into the durable pack and the build file is deleted —
//!   so the bulk phase runs `synchronous=OFF` with no journal and commits every
//!   [`COPY_BATCH`] rows instead of once (with an fsync) per row.
//! - **Memoized term mapping.** Each distinct source term is resolved and
//!   interned once, in first-seen order, so pack term ids are unchanged.
//! - **Deferred index build.** The pack's secondary `facts` indexes are
//!   dropped for the copy and recreated afterwards from their own captured
//!   `CREATE INDEX` text, so the schema is byte-for-byte what it was.
//! - **Streamed source rows.** The source is read with one cursor rather than
//!   collected into memory first.

use rusqlite::{Connection, params};
use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::types::Value;

use super::Store;
use super::freeze_io::HistoryScan;

/// The source changed between the hash scan and the copy: refuse rather than
/// build a pack whose rows the content hash does not describe.
fn changed(what: &str) -> Error {
    Error::Store(format!(
        "freeze: the graph changed while it was being archived ({what}); nothing was deleted"
    ))
}

/// Source rows copied per build-file transaction. Small under test so the
/// multi-thousand-transaction tests cross many commit boundaries.
pub(crate) const COPY_BATCH: usize = if cfg!(test) { 1_000 } else { 50_000 };

/// Source term id → build-file term id, interning each IRI once.
struct TermMap<'a> {
    src: &'a Store,
    out: &'a Connection,
    ids: HashMap<i64, i64>,
}

impl TermMap<'_> {
    fn map(&mut self, id: i64) -> Result<i64> {
        if let Some(out) = self.ids.get(&id) {
            return Ok(*out);
        }
        let out = super::intern_in_space(self.out, &self.src.resolve(id)?)?;
        self.ids.insert(id, out);
        Ok(out)
    }
}

/// Commit the open batch every [`COPY_BATCH`] rows.
struct Batch<'a> {
    conn: &'a Connection,
    rows: usize,
}

impl<'a> Batch<'a> {
    fn begin(conn: &'a Connection) -> Result<Self> {
        conn.execute_batch("BEGIN")?;
        Ok(Self { conn, rows: 0 })
    }

    fn row(&mut self) -> Result<()> {
        self.rows += 1;
        if self.rows.is_multiple_of(COPY_BATCH) {
            self.conn.execute_batch("COMMIT; BEGIN")?;
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        Ok(())
    }
}

/// Copy graph `g`'s transactions (writing and retracting) and every fact row,
/// retracted included, from `store` into graph `out_g` of the build file.
///
/// Runs on its own connection to the scratch file at `build_path`, which the
/// caller must not hold open: only an exclusive connection may drop the
/// journal, and a WAL would write every page of the copy and of each rebuilt
/// index twice (log, then checkpoint). Nothing here relies on rollback — an
/// error abandons the scratch file — and the next `Store::open` of the build
/// file restores WAL before any other write.
///
/// Returns `(facts, transactions)`. On error the build file is left mid-copy;
/// the caller never treats an `Err` here as a pack.
pub(crate) fn copy_history(
    store: &Store,
    build_path: &str,
    scan: &HistoryScan,
    out_g: i64,
) -> Result<(usize, usize)> {
    let out = Connection::open(build_path)?;
    let out_conn = &out;
    let mode: String = out_conn.query_row("PRAGMA journal_mode=OFF", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("off") {
        return Err(Error::Store(format!(
            "freeze: the archive build file {build_path:?} is held open elsewhere \
             (journal mode stayed {mode})"
        )));
    }
    // The cache also bounds the sorter's in-memory runs for the index build.
    out_conn.execute_batch(&format!(
        "PRAGMA synchronous=OFF; PRAGMA cache_size=-{}; PRAGMA threads=4",
        super::freeze_delete::bulk_cache_kib()
    ))?;
    let indexes = drop_fact_indexes(out_conn)?;

    let mut batch = Batch::begin(out_conn)?;
    let mut tx_map = HashMap::with_capacity(scan.txs.len());
    {
        let mut src = store
            .conn
            .prepare("SELECT timestamp, actor, source FROM transactions WHERE id = ?1")?;
        let mut ins = out_conn
            .prepare("INSERT INTO transactions (timestamp, actor, source) VALUES (?1, ?2, ?3)")?;
        for &old in &scan.txs {
            let (ts, actor, source): (String, Option<String>, Option<String>) = src
                .query_row(params![old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|_| changed(&format!("transaction {old} is gone")))?;
            ins.execute(params![ts, actor, source])?;
            tx_map.insert(old, out_conn.last_insert_rowid());
            batch.row()?;
        }
    }
    let unmapped =
        |what: &str, id: i64| changed(&format!("{what}transaction {id} was not in the scan"));

    let mut terms = TermMap {
        src: store,
        out: out_conn,
        ids: HashMap::new(),
    };
    let mut facts = 0usize;
    {
        let mut src = store.conn.prepare(
            "SELECT e, a, v, tx, valid_from, valid_to, op, retracted_tx \
             FROM facts WHERE rowid = ?1 AND g = ?2",
        )?;
        let mut ins = out_conn.prepare(
            "INSERT INTO facts (e,a,v,g,tx,valid_from,valid_to,op,retracted_tx) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?;
        for &rowid in &scan.rowids {
            let mut rows = src.query(params![rowid, scan.g])?;
            let Some(r) = rows.next()? else {
                return Err(changed(&format!("fact row {rowid} left the graph")));
            };
            let e = terms.map(r.get(0)?)?;
            let a = terms.map(r.get(1)?)?;
            let v: Vec<u8> = r.get(2)?;
            let v = match Value::from_bytes(&v)? {
                Value::Ref(id) => Value::Ref(terms.map(id)?).to_bytes(),
                other => other.to_bytes(),
            };
            let tx: i64 = r.get(3)?;
            let tx = *tx_map.get(&tx).ok_or_else(|| unmapped("", tx))?;
            let from: String = r.get(4)?;
            let to: Option<String> = r.get(5)?;
            let op: i64 = r.get(6)?;
            let retracted = match r.get::<_, Option<i64>>(7)? {
                Some(old) => Some(
                    *tx_map
                        .get(&old)
                        .ok_or_else(|| unmapped("retracting ", old))?,
                ),
                None => None,
            };
            ins.execute(params![e, a, v, out_g, tx, from, to, op, retracted])?;
            facts += 1;
            batch.row()?;
        }
    }
    batch.finish()?;

    for sql in &indexes {
        out_conn.execute_batch(sql)?;
    }
    Ok((facts, tx_map.len()))
}

/// Drop the build file's explicit `facts` indexes, returning their exact
/// `CREATE INDEX` statements in creation order for recreation.
fn drop_fact_indexes(conn: &Connection) -> Result<Vec<String>> {
    let found: Vec<(String, String)> = conn
        .prepare(
            "SELECT name, sql FROM sqlite_master \
             WHERE type = 'index' AND tbl_name = 'facts' AND sql IS NOT NULL \
             ORDER BY rowid",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (name, _) in &found {
        conn.execute_batch(&format!("DROP INDEX \"{}\"", name.replace('"', "\"\"")))?;
    }
    Ok(found.into_iter().map(|(_, sql)| sql).collect())
}

#[cfg(test)]
#[path = "freeze_copy_tests.rs"]
mod tests;
