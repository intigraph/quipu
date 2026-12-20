//! Version-preserving candidate probes. Legacy top-K hydration by entity
//! alone cannot recover which of several overlapping versions scored best.
use crate::vector::{VectorMatch, members, scoring, squared_norm};
use crate::{Error, Result, Store};
use rusqlite::params;
use std::collections::BTreeSet;

impl Store {
    pub(crate) fn neighborhood_vectors(
        &self,
        query: &[f32],
        eligible: &BTreeSet<i64>,
        at: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, VectorMatch)>> {
        self.ensure_vector_history_at(at)?;
        if eligible.is_empty() {
            return Ok(vec![]);
        }
        let sql = if at.is_some() {
            "SELECT text,valid_from,valid_to,embedding FROM vectors
             WHERE entity_id=?1 AND valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2)"
        } else if self.has_current_vector_index()? {
            "SELECT text,valid_from,valid_to,embedding FROM vectors INDEXED BY idx_vectors_current
             WHERE entity_id=?1 AND valid_to IS NULL"
        } else {
            "SELECT text,valid_from,valid_to,embedding FROM vectors WHERE entity_id=?1 AND +valid_to IS NULL"
        };
        let mut stmt = self.conn.prepare(sql)?;
        // Vectors have no per-version graph column. Withhold ambiguous owners
        // and verify the actual indexed text against the selected ROOT facts.
        let marked: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='named_search_entities')",
            [],
            |r| r.get(0),
        )?;
        let mut mixed=self.conn.prepare(if marked {
            "SELECT EXISTS(SELECT 1 FROM main.named_search_entities WHERE entity_id=?1)
             OR EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g<>0 AND op=1
              AND ((?2 IS NULL AND valid_to IS NULL) OR (valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2))))"
        } else {
            "SELECT EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g<>0 AND op=1
              AND ((?2 IS NULL AND valid_to IS NULL) OR (valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2))))"
        })?;
        let norm = squared_norm(query).sqrt();
        let mut hits = Vec::new();
        for &id in eligible {
            crate::time::check_request_deadline()?;
            let mut rows = if let Some(time) = at {
                stmt.query(params![id, time])?
            } else {
                stmt.query([id])?
            };
            let mut best: Option<VectorMatch> = None;
            let mut expected = None;
            while let Some(row) = rows.next()? {
                crate::time::check_request_deadline()?;
                if expected.is_none() {
                    if mixed.query_row(params![id, at], |r| r.get::<_, bool>(0))? {
                        break;
                    }
                    expected = Some(crate::embedding::root_text_at(self, id, at)?);
                }
                let text: String = row.get(0)?;
                if text.trim().is_empty() || expected.as_ref() != Some(&text) {
                    continue;
                }
                let bytes = row
                    .get_ref(3)?
                    .as_blob()
                    .map_err(|_| Error::Store("invalid scoped vector".into()))?;
                if bytes.len() != std::mem::size_of_val(query) {
                    return Err(Error::InvalidValue(
                        "incompatible embedding dimensions".into(),
                    ));
                }
                let score = scoring::cosine_bytes(query, bytes, norm);
                members::count_scored();
                if !score.is_finite() {
                    return Err(Error::Store("non-finite scoped embedding".into()));
                }
                let valid_from: String = row.get(1)?;
                if best.as_ref().is_none_or(|m| {
                    score > m.score || (score == m.score && valid_from < m.valid_from)
                }) {
                    best = Some(VectorMatch {
                        entity_id: id,
                        text,
                        score,
                        valid_from,
                        valid_to: row.get(2)?,
                    });
                }
            }
            if let Some(m) = best {
                hits.push((self.resolve(id)?, m));
            }
        }
        hits.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));
        hits.truncate(limit);
        Ok(hits)
    }
}
