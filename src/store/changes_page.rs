//! Bounded change pages: the one reader of a transaction's records, and pages
//! cut at a row and byte budget.
//!
//! A page used to be limited by its number of transactions only. A page over
//! a bulk load then held every record of every one of them in memory at once,
//! and a reader resuming from an old cursor could exhaust the server. Here:
//!
//! - **One transaction is read in batches** ([`TxReader`]): at most
//!   [`BATCH_ROWS`] rows or about [`BATCH_BYTES`] of records are held at a time.
//! - **A page stops at its budget** ([`Store::changes_page`]), always at a
//!   transaction boundary: the transaction that does not fit is left for the
//!   next page, and `next_tx` is the last transaction the page holds.
//! - **A transaction larger than a whole budget is never built**
//!   ([`BoundedPage::Oversized`]): the caller gets the page's envelope and a
//!   reader, and passes the records on batch by batch. It is not refused,
//!   because a cursor can only move past it by reading it.
//!
//! The budget counts records as they are encoded, so it holds for every
//! capture mode, including `new_row`. A single record is the unit: one value
//! larger than the budget is still built whole.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value as Json, json};

use super::member::{MEMBER_WALK_TXS, MemberCondition, WALK_BATCH};
use super::{Capture, ChangePage, TermScope, id_list, page_sql, scoped_page_sql};
use crate::error::{Error, Result};
use crate::store::Store;
use crate::types::Value;

/// The most records one bounded page holds.
pub const PAGE_MAX_ROWS: usize = 10_000;
/// The most encoded record bytes one bounded page holds.
pub const PAGE_MAX_BYTES: usize = 16 << 20;
/// The most rows one batch of a transaction reads.
const BATCH_ROWS: usize = 500;
/// A batch stops once its records reach this many encoded bytes.
const BATCH_BYTES: usize = 1 << 20;

/// What one page may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageBudget {
    pub rows: usize,
    pub bytes: usize,
}

impl Default for PageBudget {
    fn default() -> Self {
        Self {
            rows: PAGE_MAX_ROWS,
            bytes: PAGE_MAX_BYTES,
        }
    }
}

/// Which records a page holds, and how much value state each carries.
#[derive(Debug, Clone)]
pub struct PageScope {
    pub capture: Capture,
    /// One graph id (`0` = ROOT); `None` spans all graphs.
    pub graph: Option<i64>,
    pub terms: TermScope,
    pub member: Option<MemberCondition>,
}

impl PageScope {
    /// Every record in every graph.
    #[must_use]
    pub fn all(capture: Capture) -> Self {
        Self {
            capture,
            graph: None,
            terms: TermScope::default(),
            member: None,
        }
    }

    fn reader(&self, tx: i64, since: i64) -> TxReader {
        TxReader::new(
            tx,
            since,
            self.capture,
            self.graph.as_ref().map(std::slice::from_ref),
            &self.terms,
            self.member.as_ref(),
        )
    }
}

/// A page under a budget.
#[derive(Debug)]
pub enum BoundedPage {
    /// Whole transactions that fit the budget together.
    Page(ChangePage),
    /// The next transaction alone is over the budget.
    Oversized(Box<OversizedTx>),
}

/// One transaction larger than a page budget, not built.
#[derive(Debug)]
pub struct OversizedTx {
    /// The page this transaction is, with `records` left empty.
    pub page: ChangePage,
    /// Its records, from the first.
    pub reader: TxReader,
}

/// A position inside one transaction's records.
///
/// The log is append-only, so the rows of a committed transaction stay where
/// they are between batches and no snapshot has to be held open while a slow
/// consumer takes the last batch. [`TxReader::next_batch`] refuses to go on
/// when the store's history changed in between.
#[derive(Debug, Clone)]
pub struct TxReader {
    tx: i64,
    since: i64,
    capture: Capture,
    graphs: Option<Vec<i64>>,
    terms: TermScope,
    member: Option<MemberCondition>,
    /// The store id and log epoch the page was read from.
    source: Option<(String, String)>,
    meta: Option<TxMeta>,
    /// The last row read.
    rowid: i64,
    sequence: usize,
    done: bool,
}

type TxMeta = (Option<String>, Option<String>, Option<String>);

/// One fact row, before its terms are resolved.
struct Row {
    rowid: i64,
    e: i64,
    a: i64,
    v: Vec<u8>,
    g: i64,
    op: i32,
    valid_from: String,
    valid_to: Option<String>,
}

impl TxReader {
    fn new(
        tx: i64,
        since: i64,
        capture: Capture,
        graphs: Option<&[i64]>,
        terms: &TermScope,
        member: Option<&MemberCondition>,
    ) -> Self {
        Self {
            tx,
            since,
            capture,
            graphs: graphs.map(<[i64]>::to_vec),
            terms: terms.clone(),
            member: member.cloned(),
            source: None,
            meta: None,
            rowid: i64::MIN,
            sequence: 0,
            done: false,
        }
    }

    /// Whether every record has been read.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The next records, in write order, or `None` after the last. A batch may
    /// be empty when a `member` condition admits none of its rows.
    ///
    /// # Errors
    /// [`Error::CannotVerify`] when the store is no longer the one the page was
    /// read from, [`Error::MemberMigrationBoundary`] when the graph moved
    /// meanwhile, or a store error. The records already taken are then not a
    /// whole transaction and must not be acknowledged.
    pub fn next_batch(&mut self, store: &Store) -> Result<Option<Vec<Json>>> {
        if self.done {
            return Ok(None);
        }
        store.with_change_snapshot(|store| {
            if let Some((store_id, log_epoch)) = &self.source
                && (*store_id != store.store_id()? || *log_epoch != store.log_epoch()?)
            {
                return Err(Error::CannotVerify(format!(
                    "the change log's history changed while transaction {} was read",
                    self.tx
                )));
            }
            store.check_member_migration_boundary(self.since, self.tx, self.graphs.as_deref())?;
            store.tx_batch(self).map(|(records, _)| Some(records))
        })
    }
}

/// The records of one page, and what they add up to.
struct Fill {
    records: Vec<Json>,
    bytes: usize,
    budget: Option<PageBudget>,
}

/// What became of a transaction offered to a page.
enum Added {
    /// Taken whole, with this many records.
    Whole(usize),
    /// It does not fit beside the transactions already taken.
    Full,
    /// It does not fit an empty page.
    Oversized,
}

impl Fill {
    fn new(budget: Option<PageBudget>) -> Self {
        Self {
            records: Vec::new(),
            bytes: 0,
            budget,
        }
    }

    /// Add all of `reader`'s transaction, or none of it. At most the budget
    /// and one batch are ever held.
    fn add(&mut self, store: &Store, mut reader: TxReader) -> Result<Added> {
        let before = self.records.len();
        while !reader.done {
            let (records, bytes) = store.tx_batch(&mut reader)?;
            self.records.extend(records);
            self.bytes += bytes;
            if self
                .budget
                .is_some_and(|b| self.records.len() > b.rows || self.bytes > b.bytes)
            {
                // The page ends here, so `bytes` is not read again.
                self.records.truncate(before);
                return Ok(if before == 0 {
                    Added::Oversized
                } else {
                    Added::Full
                });
            }
        }
        Ok(Added::Whole(self.records.len() - before))
    }
}

/// Counts what a record encodes to, without keeping the text.
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn encoded_len(record: &Json) -> usize {
    let mut count = ByteCount(0);
    // Counting cannot fail, and a `Value` always serializes.
    let _ = serde_json::to_writer(&mut count, record);
    count.0
}

/// A batch's rows: after `?2` in transaction `?1`, in write order. Rowid is the
/// write order inside the transaction, and the per-entity ordering promise
/// rides on it. `+g` keeps the walk on `idx_tx`, which already is in rowid
/// order, so a batch never sorts (or reads) the rest of the transaction.
fn batch_sql(graphs: Option<&[i64]>, terms: &TermScope) -> String {
    let mut sql = String::from(
        "SELECT rowid, e, a, v, g, op, valid_from, \
         CASE WHEN retracted_tx IS NULL THEN valid_to END \
         FROM facts WHERE tx = ?1 AND rowid > ?2",
    );
    if let Some(graphs) = graphs {
        sql.push_str(&format!(" AND +g IN ({})", id_list(graphs)));
    }
    sql.push_str(&terms.sql());
    sql.push_str(" ORDER BY rowid");
    sql
}

impl Store {
    /// [`Store::changes_after_scoped`] or [`Store::changes_after_member`] under
    /// a budget: the page ends before the first transaction that would pass it.
    /// A page that ends early is not marked; as always, the reader pages on
    /// from `next_tx` until it reaches the watermark.
    ///
    /// # Errors
    /// [`Error::MemberMigrationBoundary`] as for every page, or a store error.
    pub fn changes_page(
        &self,
        since_tx: i64,
        max_txs: usize,
        scope: &PageScope,
        budget: PageBudget,
    ) -> Result<BoundedPage> {
        self.with_change_snapshot(|store| store.build_page(since_tx, max_txs, scope, Some(budget)))
    }

    /// The page without a budget, for callers that hold whole transactions.
    pub(super) fn changes_unbounded(
        &self,
        since_tx: i64,
        max_txs: usize,
        scope: &PageScope,
    ) -> Result<ChangePage> {
        self.with_change_snapshot(|store| {
            match store.build_page(since_tx, max_txs, scope, None)? {
                BoundedPage::Page(page) => Ok(page),
                BoundedPage::Oversized(_) => unreachable!("no budget to exceed"),
            }
        })
    }

    fn build_page(
        &self,
        since_tx: i64,
        max_txs: usize,
        scope: &PageScope,
        budget: Option<PageBudget>,
    ) -> Result<BoundedPage> {
        let (watermark_tx, watermark_timestamp) = self.latest_transaction()?;
        let mut fill = Fill::new(budget);
        let (next_tx, oversized) = if scope.member.is_some() {
            self.fill_walking(since_tx, max_txs, scope, watermark_tx, &mut fill)?
        } else {
            self.fill_listed(since_tx, max_txs, scope, watermark_tx, &mut fill)?
        };
        let page = ChangePage {
            records: fill.records,
            since: since_tx,
            next_tx,
            watermark_tx,
            watermark_timestamp,
            capture: scope.capture,
            store_id: self.store_id()?,
            log_epoch: self.log_epoch()?,
        };
        Ok(match oversized {
            None => BoundedPage::Page(page),
            Some(mut reader) => {
                reader.source = Some((page.store_id.clone(), page.log_epoch.clone()));
                BoundedPage::Oversized(Box::new(OversizedTx { page, reader }))
            }
        })
    }

    /// Fill a page from the first `max_txs` transactions in scope: the cursor
    /// it reaches, and the transaction it stopped at if that is oversized.
    fn fill_listed(
        &self,
        since_tx: i64,
        max_txs: usize,
        scope: &PageScope,
        watermark_tx: i64,
        fill: &mut Fill,
    ) -> Result<(i64, Option<TxReader>)> {
        let graphs = scope.graph.as_ref().map(std::slice::from_ref);
        let tx_ids = self.txs_in_scope(since_tx, max_txs, scope)?;
        let through = if graphs.is_some() || tx_ids.len() < max_txs {
            watermark_tx
        } else {
            tx_ids.last().copied().unwrap_or(since_tx)
        };
        self.check_member_migration_boundary(since_tx, through, graphs)?;
        let mut next_tx = since_tx;
        for tx in tx_ids {
            let reader = scope.reader(tx, since_tx);
            match fill.add(self, reader.clone())? {
                Added::Whole(_) => next_tx = tx,
                Added::Full => break,
                Added::Oversized => return Ok((tx, Some(reader))),
            }
        }
        Ok((next_tx, None))
    }

    /// [`Store::fill_listed`] with a membership condition, which only reading a
    /// transaction can evaluate: walk at most [`MEMBER_WALK_TXS`] of them.
    fn fill_walking(
        &self,
        since_tx: i64,
        max_txs: usize,
        scope: &PageScope,
        watermark_tx: i64,
        fill: &mut Fill,
    ) -> Result<(i64, Option<TxReader>)> {
        let graphs = scope.graph.as_ref().map(std::slice::from_ref);
        let (mut cursor, mut next_tx, mut kept, mut walked) = (since_tx, since_tx, 0, 0);
        let mut oversized = None;
        let mut reached_end = false;
        'walk: loop {
            let batch = self.txs_in_scope(cursor, WALK_BATCH, scope)?;
            if batch.is_empty() {
                // The log is walked to its end: every transaction up to the
                // last one walked was in scope and kept nothing past
                // `next_tx`, so the cursor moves past them rather than
                // re-walking them on the next wake.
                next_tx = cursor;
                reached_end = true;
                break;
            }
            for tx in batch {
                cursor = tx;
                walked += 1;
                let reader = scope.reader(tx, since_tx);
                match fill.add(self, reader.clone())? {
                    Added::Whole(0) => {}
                    Added::Whole(_) => {
                        kept += 1;
                        next_tx = tx;
                    }
                    Added::Full => break 'walk,
                    Added::Oversized => {
                        next_tx = tx;
                        oversized = Some(reader);
                        break 'walk;
                    }
                }
                if kept >= max_txs {
                    break 'walk;
                }
                if walked >= MEMBER_WALK_TXS {
                    next_tx = tx;
                    break 'walk;
                }
            }
        }
        let through = if graphs.is_some() || reached_end {
            watermark_tx
        } else {
            cursor
        };
        self.check_member_migration_boundary(since_tx, through, graphs)?;
        Ok((next_tx, oversized))
    }

    /// The first `limit` transactions after `after` with a row in scope.
    /// Retracts insert an op=0 row at their own tx, so `tx > after` alone sees
    /// them.
    fn txs_in_scope(&self, after: i64, limit: usize, scope: &PageScope) -> Result<Vec<i64>> {
        let sql = if scope.terms.is_unscoped() {
            page_sql(scope.graph.is_some()).to_string()
        } else {
            scoped_page_sql(scope.graph.is_some(), &scope.terms)
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let limit = limit as i64;
        let ids = match scope.graph {
            Some(g) => stmt
                .query_map(params![after, limit, g], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?,
            None => stmt
                .query_map(params![after, limit], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?,
        };
        Ok(ids)
    }

    /// Append every record `tx` wrote in `graphs` and `scope`.
    pub(crate) fn records_for_tx(
        &self,
        tx: i64,
        capture: Capture,
        graphs: Option<&[i64]>,
        scope: &TermScope,
        out: &mut Vec<Json>,
    ) -> Result<()> {
        let mut reader = TxReader::new(tx, 0, capture, graphs, scope, None);
        while !reader.done {
            out.extend(self.tx_batch(&mut reader)?.0);
        }
        Ok(())
    }

    /// Read on from `at`: its next records and their encoded size.
    fn tx_batch(&self, at: &mut TxReader) -> Result<(Vec<Json>, usize)> {
        let (rows, last) = self.batch_rows(at)?;
        let admitted = match &at.member {
            None => None,
            Some(member) => {
                let pairs: Vec<(i64, i64)> = rows.iter().map(|r| (r.g, r.e)).collect();
                Some(self.member_pairs(at.tx, member, &pairs)?.0)
            }
        };
        if at.meta.is_none() {
            at.meta = Some(self.tx_meta(at.tx)?);
        }
        let (mut records, mut bytes) = (Vec::new(), 0);
        let read = rows.len();
        for (i, row) in rows.into_iter().enumerate() {
            at.rowid = row.rowid;
            if admitted
                .as_ref()
                .is_some_and(|pairs| !pairs.contains(&(row.g, row.e)))
            {
                continue;
            }
            let record = self.change_record(at, &row)?;
            at.sequence += 1;
            bytes += encoded_len(&record);
            records.push(record);
            // A `new_row` record can be far larger than its row, so the batch
            // is measured again here. What is left is read by the next one.
            if bytes >= BATCH_BYTES && i + 1 < read {
                return Ok((records, bytes));
            }
        }
        at.done = last;
        Ok((records, bytes))
    }

    /// The rows of one batch, and whether they are the transaction's last.
    fn batch_rows(&self, at: &TxReader) -> Result<(Vec<Row>, bool)> {
        let mut stmt = self
            .conn
            .prepare(&batch_sql(at.graphs.as_deref(), &at.terms))?;
        let mut found = stmt.query(params![at.tx, at.rowid])?;
        let (mut rows, mut bytes) = (Vec::new(), 0);
        while rows.len() < BATCH_ROWS && bytes < BATCH_BYTES {
            let Some(r) = found.next()? else {
                return Ok((rows, true));
            };
            let row = Row {
                rowid: r.get(0)?,
                e: r.get(1)?,
                a: r.get(2)?,
                v: r.get(3)?,
                g: r.get(4)?,
                op: r.get(5)?,
                valid_from: r.get(6)?,
                valid_to: r.get(7)?,
            };
            bytes += row.v.len();
            rows.push(row);
        }
        Ok((rows, false))
    }

    fn tx_meta(&self, tx: i64) -> Result<TxMeta> {
        Ok(self
            .conn
            .query_row(
                "SELECT timestamp, actor, source FROM transactions WHERE id = ?1",
                params![tx],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    fn change_record(&self, at: &TxReader, row: &Row) -> Result<Json> {
        let value = Value::from_bytes(&row.v)?;
        let op_name = match row.op {
            0 => "retract",
            2 => "tombstone",
            _ => "assert",
        };
        let (timestamp, actor, source) = at
            .meta
            .as_ref()
            .map_or((&None, &None, &None), |m| (&m.0, &m.1, &m.2));
        let mut record = json!({
            "tx": at.tx,
            "sequence": at.sequence,
            "timestamp": timestamp,
            "actor": actor,
            "source": source,
            "op": op_name,
            "graph": if row.g == 0 { "ROOT".to_string() } else { self.resolve(row.g)? },
            "entity": self.resolve(row.e)?,
            "attribute": self.resolve(row.a)?,
            "valid_from": row.valid_from,
            "valid_to": row.valid_to,
        });
        if row.op == 0 {
            record["retracted_valid_at"] =
                json!(self.retracted_valid_at(at.tx, row.e, row.a, &row.v, row.g)?);
        }
        match (op_name, at.capture) {
            // A retract under new_values identifies the fact but not the
            // value it ended — the mode exists for consumers that only
            // mirror current state.
            ("retract", Capture::NewValues) => {}
            ("retract", _) => record["old_value"] = self.value_json(&value)?,
            _ => record["value"] = self.value_json(&value)?,
        }
        if at.capture == Capture::NewRow {
            record["row"] = self.row_as_of(row.e, row.g, at.tx)?;
        }
        Ok(record)
    }
}

#[cfg(test)]
#[path = "changes_page_tests.rs"]
mod tests;
