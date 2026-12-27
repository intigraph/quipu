//! Fence bookkeeping for the journaled reverse.
use super::*;

/// Fence rows lifted for the length of the step-3 savepoint.
pub(super) struct HeldFence {
    graph: String,
    sources: Vec<String>,
}

impl HeldFence {
    pub(super) fn source_rows(&self) -> u64 {
        self.sources.len() as u64
    }
}

impl Store {
    pub(super) fn has_source_fence(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = ?1)",
            [SOURCE_FENCE_TABLE],
            |r| r.get(0),
        )?)
    }

    /// Producer source rows of this graph's fence.
    pub(super) fn source_fence_rows(&self, graph: &str) -> Result<u64> {
        if !self.has_source_fence()? {
            return Ok(0);
        }
        let rows: i64 = self.conn.query_row(
            &format!("SELECT count(*) FROM {SOURCE_FENCE_TABLE} WHERE graph = ?1"),
            [graph],
            |r| r.get(0),
        )?;
        Ok(rows.cast_unsigned())
    }

    /// Step 2: move the graph's fence row and its producer source rows to
    /// the new epoch. The triggers keep refusing every other writer.
    pub(super) fn set_fence_epoch(
        &self,
        tx: &rusqlite::Transaction<'_>,
        graph: &str,
        revision: i64,
        generation: i64,
    ) -> Result<()> {
        tx.execute(
            &format!(
                "UPDATE {FENCE_TABLE} SET catalog_revision = ?2, generation = ?3 WHERE iri = ?1"
            ),
            params![graph, revision, generation],
        )?;
        if self.has_source_fence()? {
            tx.execute(
                &format!(
                    "UPDATE {SOURCE_FENCE_TABLE} SET catalog_revision = ?2, generation = ?3 \
                     WHERE graph = ?1"
                ),
                params![graph, revision, generation],
            )?;
        }
        Ok(())
    }

    pub(super) fn take_fence_rows(&self, graph: &str) -> Result<HeldFence> {
        let sources = if self.has_source_fence()? {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT source FROM {SOURCE_FENCE_TABLE} WHERE graph = ?1 ORDER BY source"
            ))?;
            let rows = stmt
                .query_map([graph], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            self.conn.execute(
                &format!("DELETE FROM {SOURCE_FENCE_TABLE} WHERE graph = ?1"),
                [graph],
            )?;
            rows
        } else {
            Vec::new()
        };
        self.conn.execute(
            &format!("DELETE FROM {FENCE_TABLE} WHERE iri = ?1"),
            [graph],
        )?;
        Ok(HeldFence {
            graph: graph.to_string(),
            sources,
        })
    }

    pub(super) fn restore_fence_rows(
        &self,
        held: &HeldFence,
        revision: i64,
        generation: i64,
    ) -> Result<()> {
        let now = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
        self.conn.execute(
            &format!(
                "INSERT INTO {FENCE_TABLE}(iri, catalog_revision, generation, fenced_at) \
                 VALUES (?1, ?2, ?3, {now})"
            ),
            params![held.graph, revision, generation],
        )?;
        for source in &held.sources {
            self.conn.execute(
                &format!(
                    "INSERT INTO {SOURCE_FENCE_TABLE}(source, graph, catalog_revision, generation, fenced_at) \
                     VALUES (?1, ?2, ?3, ?4, {now})"
                ),
                params![source, held.graph, revision, generation],
            )?;
        }
        Ok(())
    }
}
