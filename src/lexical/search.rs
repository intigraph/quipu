use super::*;

#[path = "search_order.rs"]
mod order;

#[path = "search_evidence.rs"]
mod evidence;

pub(super) const ENTITY_MATCHES: &str = "SELECT f.e AS entity_id,f.g AS graph_id FROM lexical_fts JOIN facts f ON f.rowid=-lexical_fts.rowid WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid<0 AND f.g IN (SELECT value FROM json_each(?3))";

impl Store {
    pub fn keyword_search(
        &self,
        query: &str,
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<VectorMatch>> {
        Ok(self
            .keyword_search_hits(query, limit, valid_at, allowed)?
            .into_iter()
            .map(|h| h.matched)
            .collect())
    }

    pub fn keyword_search_hits(
        &self,
        query: &str,
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<LexicalMatch>> {
        self.keyword_search_hits_in_graphs(query, limit, valid_at, allowed, &[0])
    }

    pub fn keyword_search_hits_in_graphs(
        &self,
        query: &str,
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
        graphs: &[i64],
    ) -> Result<Vec<LexicalMatch>> {
        Ok(self
            .keyword_search_request((query, None), limit, valid_at, allowed, graphs)?
            .0)
    }

    pub(crate) fn keyword_search_request(
        &self,
        query: (&str, Option<&[String]>),
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
        graphs: &[i64],
    ) -> Result<(Vec<LexicalMatch>, Option<KeywordBound>)> {
        let started = crate::time::Stopwatch::start();
        let deadline = crate::time::request_deadline().or_else(|| {
            let ms = self.search_config().query_timeout_ms;
            (ms > 0).then(|| crate::time::Deadline::after_millis(ms))
        });
        let _guard = deadline
            .map(|d| crate::sparql::ProgressGuard::install(&self.conn, d))
            .transpose()?;
        let result = self.keyword_search_inner(query, limit, valid_at, allowed, graphs);
        match result {
            Err(_) if deadline.is_some_and(|d| d.passed()) => Err(Error::QueryTimeout {
                elapsed_ms: started.elapsed_ms(),
                limit_ms: deadline.map_or_else(Default::default, |d| d.millis_from(&started)),
            }),
            other => other,
        }
    }

    pub(crate) fn keyword_search_inner(
        &self,
        query: (&str, Option<&[String]>),
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
        graphs: &[i64],
    ) -> Result<(Vec<LexicalMatch>, Option<KeywordBound>)> {
        if !self.search_config().keyword {
            return Err(Error::InvalidValue(
                "keyword search is disabled ([quipu.search] keyword = false)".into(),
            ));
        }
        // Cheap state check: never count the index on a search request.
        let state: Option<bool> = if self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='lexical_progress')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            self.conn
                .query_row(
                    "SELECT complete FROM lexical_progress WHERE id=1",
                    [],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            None
        };
        if state != Some(true) {
            return Err(Error::InvalidValue(
                "keyword index is not ready; run bounded lexical backfill batches".into(),
            ));
        }
        if graphs.iter().any(|g| *g != 0) && !self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('lexical_progress') WHERE name='scope_version')", [], |r| r.get::<_, bool>(0))? {
            return Err(Error::InvalidValue("named-graph keyword index needs an explicit bounded backfill upgrade".into()));
        }
        let expr = match_expression(query.0)?;
        let mut predicates = Vec::new();
        let expr = if let Some(fields) = query.1 {
            let mut columns = vec!["attributes"];
            for field in fields {
                match field.as_str() {
                    "title" => {
                        columns.push("label");
                        predicates.extend([
                            "http://www.w3.org/2000/01/rdf-schema#label",
                            "http://www.w3.org/2004/02/skos/core#prefLabel",
                            "http://schema.org/name",
                            "https://schema.org/name",
                            "http://purl.org/dc/terms/title",
                            "http://purl.org/dc/elements/1.1/title",
                        ]);
                    }
                    "description" => {
                        columns.push("description");
                        predicates.extend([
                            "http://www.w3.org/2000/01/rdf-schema#comment",
                            "http://www.w3.org/2004/02/skos/core#definition",
                            "http://schema.org/description",
                            "https://schema.org/description",
                            "http://purl.org/dc/terms/description",
                            "http://purl.org/dc/elements/1.1/description",
                        ]);
                    }
                    _ => return Err(Error::InvalidValue("unknown keyword field".into())),
                }
            }
            format!("{{{}}} : ({expr})", columns.join(" "))
        } else {
            expr
        };
        let max = self.search_config().keyword_rank_max_documents;
        let (expr, bound) = rank_bound::select(&self.conn, expr, max)?;
        let Some(expr) = expr else {
            return Ok((Vec::new(), bound));
        };
        // Rank on identities and score only; evidence is rendered for the
        // retained winners afterwards (see `evidence`).
        let sql = format!(
            "SELECT {rank} {from}
            WHERE lexical_fts MATCH ?1 AND (?2 IS NULL OR lexical_fts.rowid>0) AND f.g IN (SELECT value FROM json_each(?3)) AND f.op=1
            AND ((?2 IS NULL AND f.valid_to IS NULL) OR (?2 IS NOT NULL AND f.valid_from<=?2 AND (f.valid_to IS NULL OR f.valid_to>?2)))
            ORDER BY {bm25}, f.e, f.rowid",
            rank = evidence::RANK_COLUMNS,
            from = evidence::FROM,
            bm25 = evidence::BM25,
        );
        // Prefer the canonical entity document when it covers the query.
        // Assertion rows remain the fallback for full bodies beyond the suffix
        // bound, and for historical and language/datatype-specific evidence.
        let sql = if query.1.is_some() {
            sql.replace(
                "WHERE lexical_fts MATCH ?1 AND",
                "WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid>0 AND f.a IN (SELECT id FROM terms WHERE iri IN (SELECT value FROM json_each(?4))) AND",
            )
        } else if valid_at.is_none() && self.entity_lexical_ready()? {
            // Negative FTS rowids already identify the representative fact.
            // Drive from MATCH and probe that fact's rowid; joining the mapping
            // by -fact_id otherwise restarts FTS once per mapped document.
            format!("WITH entity_matches AS MATERIALIZED ({ENTITY_MATCHES}) {}",
                sql.replace("WHERE lexical_fts MATCH ?1 AND", "WHERE lexical_fts MATCH ?1 AND (lexical_fts.rowid<0 OR language IS NOT NULL OR datatype IS NOT NULL OR NOT EXISTS(SELECT 1 FROM entity_matches em WHERE em.entity_id=f.e AND em.graph_id=f.g)) AND"))
        } else {
            sql
        };
        // Let FTS5 supply score order instead of SQLite's general-purpose
        // sorter, so the cursor stops at the cutoff score. Ties at the cutoff
        // are resolved in `rank_winners`; evidence is rendered for winners only.
        let sql = order::stream_sql(&sql);
        let graph_json =
            serde_json::to_string(graphs).map_err(|e| Error::InvalidValue(e.to_string()))?;
        let predicate_json =
            serde_json::to_string(&predicates).map_err(|e| Error::InvalidValue(e.to_string()))?;
        let hits = evidence::in_snapshot(&self.conn, || {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = if query.1.is_some() {
                stmt.query(params![expr, valid_at, graph_json, predicate_json])?
            } else {
                stmt.query(params![expr, valid_at, graph_json])?
            };
            let winners = self.rank_winners(&mut rows, limit.max(1), allowed)?;
            drop(rows);
            evidence::render(&self.conn, &expr, &winners)
        })?;
        Ok((hits, bound))
    }

    /// Consume the score-ordered cursor, keeping at most `limit` winners: one
    /// fact per entity, deterministic entity/fact order on score ties.
    fn rank_winners(
        &self,
        rows: &mut rusqlite::Rows<'_>,
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<evidence::Winner>> {
        // `limit` is caller-supplied and may be huge; grow with actual winners.
        let mut out: Vec<evidence::Winner> = Vec::new();
        while let Some(r) = rows.next()? {
            let hit = evidence::Winner::read(r)?;
            if out.len() >= limit && hit.score < out.last().unwrap().score {
                break;
            }
            if let Some(scope) = allowed
                && !scope.contains(&self.resolve(hit.entity_id)?)
            {
                continue;
            }
            if let Some(position) = out.iter().position(|w| w.entity_id == hit.entity_id) {
                let previous = &out[position];
                if hit.score < previous.score || hit.fact_id >= previous.fact_id {
                    continue;
                }
                out.remove(position);
            }
            if out.len() >= limit
                && hit.score == out.last().unwrap().score
                && hit.entity_id > out.last().unwrap().entity_id
            {
                continue;
            }
            out.push(hit);
            order::sort(&mut out);
            out.truncate(limit);
        }
        Ok(out)
    }
}
