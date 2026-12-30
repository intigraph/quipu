//! Survivor-metadata probes for vector search (the `sqlite_metadata` phase).

use rusqlite::params;

use super::VectorMatch;
use crate::{Result, Store};

/// Survivor metadata for a current search; served by `idx_vectors_current`.
pub(crate) const CURRENT_TEXT_SQL: &str = "SELECT text, valid_from, valid_to FROM vectors \
     WHERE entity_id = ?1 AND valid_to IS NULL LIMIT 1";
/// Survivor metadata as of ?2. Descending: the newest version starting at or
/// before ?2 is the one valid at ?2, so the probe stops at its first row instead
/// of walking the entity's history from the oldest version.
pub(crate) const AS_OF_TEXT_SQL: &str = "SELECT text, valid_from, valid_to FROM vectors \
     WHERE entity_id = ?1 AND valid_from <= ?2 AND (valid_to IS NULL OR valid_to > ?2) \
     ORDER BY valid_from DESC LIMIT 1";

#[cfg(test)]
thread_local! {
    /// Text rows read for search results on this thread (cost regression tests).
    pub(crate) static TEXT_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Store {
    /// Text and validity for scored survivors, in the order given (same
    /// validity filter as the scan, so the row scored is the row read back).
    pub(super) fn fetch_vector_matches(
        &self,
        scored: Vec<(i64, f64)>,
        valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>> {
        // Fetch text + validity for the survivors only (same validity filter, so
        // the row scored is the row read back).
        let text_sql = if valid_at.is_some() {
            AS_OF_TEXT_SQL
        } else {
            CURRENT_TEXT_SQL
        };
        let mut text_stmt = self.conn.prepare(text_sql)?;
        let mut matches = Vec::with_capacity(scored.len());
        for (entity_id, score) in scored {
            #[cfg(test)]
            TEXT_ROWS.with(|c| c.set(c.get() + 1));
            let row = if let Some(vt) = valid_at {
                text_stmt.query_row(params![entity_id, vt], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
            } else {
                text_stmt.query_row(params![entity_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
            };
            // A vector removed between the two queries is simply skipped.
            if let Ok((text, valid_from, valid_to)) = row {
                matches.push(VectorMatch {
                    entity_id,
                    text,
                    score,
                    valid_from,
                    valid_to,
                });
            }
        }
        self.ensure_vector_history_at(valid_at)?;
        Ok(matches)
    }
}
