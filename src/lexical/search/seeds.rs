//! Title-only discovery inside the caller's existing snapshot and deadline.
use super::{RANK, Result, Store, TITLE_PREDICATES, match_expression, order, rank_bound};
use rusqlite::params;

type SeedRows = Vec<(i64, i64)>;

impl Store {
    /// Return (entity, assertion rowid) in seed rank order and any lexical guard.
    pub(crate) fn title_seed_hits(
        &self,
        query: &str,
        limit: usize,
        at: Option<&str>,
    ) -> Result<(SeedRows, bool)> {
        let expr = format!("{{attributes label}} : ({})", match_expression(query)?);
        let (expr, bound) = rank_bound::select(
            &self.conn,
            expr,
            self.search_config().keyword_rank_max_documents,
        )?;
        let Some(expr) = expr else {
            return Ok((vec![], true));
        };
        let sql = order::stream_sql(
            RANK,
            "lexical_fts.rowid>0 AND f.g=0 AND f.op=1
            AND f.a IN (SELECT id FROM terms WHERE iri IN (SELECT value FROM json_each(?3)))
            AND ((?2 IS NULL AND f.valid_to IS NULL) OR
                 (f.valid_from<=?2 AND (f.valid_to IS NULL OR f.valid_to>?2)))",
        );
        // Legacy keyword ties use term IDs. Resolve ties here before truncating,
        // including ties between assertions of the same entity.
        let mut stmt = self
            .conn
            .prepare(&(sql + ", entity_iri, lexical_fts.rowid"))?;
        let mut rows = stmt.query(params![
            expr,
            at,
            serde_json::json!(TITLE_PREDICATES).to_string()
        ])?;
        let mut seeds = Vec::new();
        while let Some(row) = rows.next()? {
            crate::time::check_request_deadline()?;
            let id: i64 = row.get(0)?;
            if !seeds.iter().any(|&(e, _)| e == id) {
                seeds.push((id, row.get(3)?));
                if seeds.len() == limit {
                    break;
                }
            }
        }
        Ok((seeds, bound.is_some()))
    }
}
