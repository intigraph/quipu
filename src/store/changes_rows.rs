//! The reads behind a graph-set page: which index finds the page's
//! transactions, and bounded row counts per transaction.
//!
//! Two indexes can find the first transactions after a cursor that wrote one
//! of a set of graphs:
//!
//! - [`PageRead::Log`] walks `idx_tx` in commit order and stops when the page
//!   is full. It is right for a graph with many rows, or a cursor near the
//!   head (see `page_sql`). From an old cursor, a small graph written late in
//!   the log makes it visit every row before that graph's first.
//! - [`PageRead::Graph`] reads the graphs' rows through `idx_geav` and sorts
//!   them by transaction. It costs the graphs' whole size at any cursor.
//!
//! Both return the same rows in the same order. [`Store::page_read`] picks one
//! by comparing their costs, and never counts a large graph in full to do it.
use rusqlite::{OptionalExtension, params};

use super::{Store, id_list};
use crate::error::Result;

/// A graph read is chosen only for graphs below this many rows. A page repeats
/// the read, so this bounds what one page can cost.
const GRAPH_ROW_LIMIT: i64 = 10_000;
/// How many log rows one graph row must save. A graph row is found by a random
/// table lookup, a log row by a nearly sequential one: about 0.45 against 0.07
/// microseconds, on a cached synthetic table of a million rows.
const LOG_ROWS_PER_GRAPH_ROW: i64 = 8;

/// The index that finds a page's transactions. The answer is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageRead {
    /// Commit order through `idx_tx`, up to a full page.
    Log,
    /// Every row of the graphs through `idx_geav`, then sorted.
    Graph,
}

impl PageRead {
    /// The rows of `graphs` after the cursor `?1`, as a `FROM` and `WHERE`.
    /// Graph ids are integers, so they are written into the SQL directly.
    /// `served` is [`Store::served_rows`].
    fn rows(self, graphs: &[i64], served: &str) -> String {
        let ids = id_list(graphs);
        match self {
            // `+g` keeps the graph test out of index selection (`page_sql`).
            Self::Log => format!("facts WHERE tx > ?1 AND +g IN ({ids}){served}"),
            Self::Graph => {
                format!("facts INDEXED BY idx_geav WHERE tx > ?1 AND g IN ({ids}){served}")
            }
        }
    }

    /// The first `?2` transactions after the cursor.
    pub(super) fn txs_sql(self, graphs: &[i64], served: &str) -> String {
        format!(
            "SELECT DISTINCT tx FROM {} ORDER BY tx LIMIT ?2",
            self.rows(graphs, served)
        )
    }

    /// The same transactions up to the head `?3`, each with its row count.
    pub(super) fn counts_sql(self, graphs: &[i64], served: &str) -> String {
        format!(
            "SELECT tx, COUNT(*) FROM {} AND tx <= ?3 GROUP BY tx ORDER BY tx LIMIT ?2",
            self.rows(graphs, served)
        )
    }
}

/// The graph size at which a log read is chosen, given the rows after the
/// cursor. Counting a graph stops here.
pub(super) fn graph_row_cap(log_rows: i64) -> i64 {
    (log_rows / LOG_ROWS_PER_GRAPH_ROW).min(GRAPH_ROW_LIMIT)
}

impl Store {
    /// The cheaper read for the transactions after `since_tx` in `graphs`.
    pub(super) fn page_read(&self, since_tx: i64, graphs: &[i64]) -> Result<PageRead> {
        // The log is append-only, so rowids follow commit order and the rows
        // after the cursor are a difference of two index lookups. Where they do
        // not, this is only an estimate, and either read is still correct.
        let first: Option<i64> = self
            .conn
            .query_row(
                "SELECT rowid FROM facts WHERE tx > ?1 ORDER BY tx, rowid LIMIT 1",
                params![since_tx],
                |r| r.get(0),
            )
            .optional()?;
        let Some(first) = first else {
            return Ok(PageRead::Log);
        };
        let last: i64 = self
            .conn
            .query_row("SELECT MAX(rowid) FROM facts", [], |r| r.get(0))?;
        let cap = graph_row_cap(last - first + 1);
        if cap <= 0 {
            return Ok(PageRead::Log);
        }
        let graph_rows: i64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM facts INDEXED BY idx_geav \
                 WHERE g IN ({}) LIMIT ?1)",
                id_list(graphs)
            ),
            params![cap],
            |r| r.get(0),
        )?;
        Ok(if graph_rows < cap {
            PageRead::Graph
        } else {
            PageRead::Log
        })
    }

    /// The first `max_txs` transactions after `since_tx` that wrote `graphs`.
    pub(super) fn txs_in_graphs(
        &self,
        read: PageRead,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
    ) -> Result<Vec<i64>> {
        Ok(self
            .conn
            .prepare(&read.txs_sql(graphs, self.served_rows()?))?
            .query_map(params![since_tx, max_txs as i64], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?)
    }

    /// Rows per transaction in `graphs`, after `since_tx` and up to `head`.
    pub(crate) fn tx_rows_through(
        &self,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
        head: i64,
    ) -> Result<Vec<(i64, u64)>> {
        self.check_member_migration_boundary(since_tx, head, Some(graphs))?;
        let read = self.page_read(since_tx, graphs)?;
        self.tx_rows_by(read, since_tx, max_txs, graphs, head)
    }

    pub(super) fn tx_rows_by(
        &self,
        read: PageRead,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
        head: i64,
    ) -> Result<Vec<(i64, u64)>> {
        let rows = self
            .conn
            .prepare(&read.counts_sql(graphs, self.served_rows()?))?
            .query_map(params![since_tx, max_txs as i64, head], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "changes_rows_tests.rs"]
mod tests;
