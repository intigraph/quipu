//! Buffered fact-claim inserts for the staging loop.
//!
//! Inside an open transaction every write statement opens a statement
//! savepoint, and FTS5 flushes its pending terms to a fresh segment on each
//! savepoint. One `INSERT INTO facts` per claim therefore cut one lexical and
//! one substring segment per claim, and each new segment paid incremental merge
//! work. Writing the buffered claims in one multi-row statement keeps them in a
//! single pending batch. Rows run in the same order with the same per-row
//! triggers and upsert semantics as the old sequential statements.
use super::Store;
use crate::Result;
use rusqlite::types::ToSql;
use std::collections::HashSet;

#[cfg(test)]
#[path = "claim_batch_tests.rs"]
mod tests;

/// Rows per statement: 8 parameters each, well under SQLite's variable limit.
const CHUNK: usize = 256;
const HEAD: &str = "INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op) VALUES";
const TAIL: &str = " ON CONFLICT(e,a,v,tx) DO UPDATE SET valid_from=excluded.valid_from,valid_to=excluded.valid_to,op=excluded.op,retracted_tx=NULL";

/// One `facts` row exactly as the old per-claim statement bound it.
pub(super) struct Row {
    pub e: i64,
    pub a: i64,
    pub v: Vec<u8>,
    pub g: i64,
    pub tx: i64,
    pub valid_from: String,
    pub valid_to: Option<String>,
    pub op: i32,
}

#[cfg(test)]
thread_local! {
    /// Differential tests write each claim in its own statement, as before.
    pub(super) static EAGER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Claims staged but not yet written. A read of `(e, a)` must flush first:
/// every claim lookup filters on both, so a read that matches no buffered
/// pair returns the same rows whether or not the buffer was written.
#[derive(Default)]
pub(super) struct ClaimBatch {
    rows: Vec<Row>,
    pairs: HashSet<(i64, i64)>,
}

impl ClaimBatch {
    pub(super) fn push(&mut self, store: &Store, row: Row) -> Result<()> {
        self.pairs.insert((row.e, row.a));
        self.rows.push(row);
        #[cfg(test)]
        if EAGER.with(std::cell::Cell::get) {
            return self.flush(store);
        }
        let _ = store;
        Ok(())
    }

    pub(super) fn touches(&self, e: i64, a: i64) -> bool {
        self.pairs.contains(&(e, a))
    }

    /// Write `(e, a)`'s buffered claims (and everything before them, keeping
    /// insertion order) before a read or write that depends on them.
    pub(super) fn flush_for(&mut self, store: &Store, e: i64, a: i64) -> Result<()> {
        if self.touches(e, a) {
            self.flush(store)?;
        }
        Ok(())
    }

    pub(super) fn flush(&mut self, store: &Store) -> Result<()> {
        for chunk in self.rows.chunks(CHUNK) {
            let values = vec!["(?,?,?,?,?,?,?,?)"; chunk.len()].join(",");
            let sql = format!("{HEAD}{values}{TAIL}");
            let mut params: Vec<&dyn ToSql> = Vec::with_capacity(chunk.len() * 8);
            for row in chunk {
                params.extend([
                    &row.e as &dyn ToSql,
                    &row.a,
                    &row.v,
                    &row.g,
                    &row.tx,
                    &row.valid_from,
                    &row.valid_to,
                    &row.op,
                ]);
            }
            // Repeated episode shapes also produce the same short tail on
            // every delivery. Bound the number of cached tail sizes so large
            // imports cannot fill the connection cache with insert variants.
            if chunk.len() <= 32 || chunk.len() == CHUNK {
                store.prepare_cached(&sql)?.execute(params.as_slice())?;
            } else {
                store.prepare(&sql)?.execute(params.as_slice())?;
            }
        }
        self.rows.clear();
        self.pairs.clear();
        Ok(())
    }
}
