//! Assertion-level BM25 on a pinned ROOT neighborhood. Synthetic entity
//! documents do not identify the assertion supplying a matching field.
use super::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

impl Store {
    pub(crate) fn neighborhood_keyword(
        &self,
        query: &str,
        eligible: &BTreeSet<i64>,
        at: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<Json>, Option<KeywordBound>)> {
        if eligible.is_empty() {
            return Ok((vec![], None));
        }
        let (expr, bound) = rank_bound::select(
            &self.conn,
            match_expression(query)?,
            self.search_config().keyword_rank_max_documents,
        )?;
        let Some(expr) = expr else {
            return Ok((vec![], bound));
        };
        let sql = order::stream_sql(
            &format!("{RANK}, {EVIDENCE}, f.a, f.v, f.tx"),
            "lexical_fts.rowid>0 AND f.g=0 AND f.op=1
             AND f.e IN (SELECT value FROM json_each(?3))
             AND ((?2 IS NULL AND f.valid_to IS NULL) OR
                  (f.valid_from<=?2 AND (f.valid_to IS NULL OR f.valid_to>?2)))",
        );
        let mut stmt = self
            .conn
            .prepare(&(sql + ", entity_iri, f.tx, (SELECT iri FROM terms WHERE id=f.a), f.v"))?;
        let mut rows = stmt.query(params![expr, at, json!(eligible).to_string()])?;
        let mut seen = BTreeSet::new();
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            crate::time::check_request_deadline()?;
            if !seen.insert(row.get::<_, i64>(0)?) {
                continue;
            }
            let hit = evidence(row)?;
            let m = hit.matched;
            let iri = self.resolve(m.entity_id)?;
            let term = Value::from_bytes(&row.get::<_, Vec<u8>>(13)?)?;
            hits.push(json!({
                "entity":iri, "score":m.score, "bm25":-m.score, "text":m.text,
                "valid_from":m.valid_from, "valid_to":m.valid_to, "matched_fields":hit.matched_fields,
                "keyword_source":{"subject":iri,"predicate":self.resolve(row.get(12)?)?,
                    "object":crate::rdf_terms_v2::cell(self,&term)?, "tx":row.get::<_,i64>(14)?,
                    "graph":crate::schema::ROOT_GRAPH_IRI, "text":m.text,
                    "valid_from":m.valid_from,"valid_to":m.valid_to}
            }));
            if hits.len() == limit {
                break;
            }
        }
        Ok((hits, bound))
    }
}
