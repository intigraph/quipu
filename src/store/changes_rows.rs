//! Bounded row counts per transaction, through an explicit head.
use rusqlite::params;

use super::{Store, id_list};
use crate::error::Result;

impl Store {
    /// Rows per transaction in `graphs`, after `since_tx` and up to `head`.
    pub(crate) fn tx_rows_through(
        &self,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
        head: i64,
    ) -> Result<Vec<(i64, u64)>> {
        self.check_member_migration_boundary(since_tx, head, Some(graphs))?;
        let sql = format!(
            "SELECT tx, COUNT(*) FROM facts WHERE tx > ?1 AND tx <= ?3 AND +g IN ({}) \
             GROUP BY tx ORDER BY tx LIMIT ?2",
            id_list(graphs)
        );
        let rows = self
            .conn
            .prepare(&sql)?
            .query_map(params![since_tx, max_txs as i64, head], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
}
