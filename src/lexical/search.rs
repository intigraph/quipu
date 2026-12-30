use super::*;

#[path = "search_order.rs"]
mod order;

pub(super) const ENTITY_MATCHES: &str = "SELECT f.e AS entity_id,f.g AS graph_id FROM lexical_fts JOIN facts f ON f.rowid=-lexical_fts.rowid WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid<0 AND f.g IN (SELECT value FROM json_each(?3))";

const TITLE_PREDICATES: &[&str] = &[
    "http://www.w3.org/2000/01/rdf-schema#label",
    "http://www.w3.org/2004/02/skos/core#prefLabel",
    "http://schema.org/name",
    "https://schema.org/name",
    "http://purl.org/dc/terms/title",
    "http://purl.org/dc/elements/1.1/title",
];

#[cfg(feature = "owl")]
mod neighborhood;
#[cfg(feature = "owl")]
mod seeds;

const RANK: &str = "f.e, -bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.g, lexical_fts.rowid";
const EVIDENCE: &str = "CASE WHEN lexical_fts.rowid<0 THEN description ELSE coalesce(nullif(label,''),nullif(alt_label,''),nullif(description,''),nullif(attributes,''),nullif(type_names,''),iri_tokens) END, f.valid_from, f.valid_to, language, datatype, type_iri,
    CASE WHEN highlight(lexical_fts,0,char(30),char(31)) != label THEN 'label,' ELSE '' END ||
    CASE WHEN highlight(lexical_fts,1,char(30),char(31)) != alt_label THEN 'alt_label,' ELSE '' END ||
    CASE WHEN highlight(lexical_fts,2,char(30),char(31)) != description THEN 'description,' ELSE '' END ||
    CASE WHEN highlight(lexical_fts,3,char(30),char(31)) != attributes THEN 'attributes,' ELSE '' END ||
    CASE WHEN highlight(lexical_fts,4,char(30),char(31)) != type_names THEN 'type_names,' ELSE '' END ||
    CASE WHEN highlight(lexical_fts,5,char(30),char(31)) != iri_tokens THEN 'iri_tokens,' ELSE '' END,
    snippet(lexical_fts,-1,char(30),char(31),'…',32)";

fn evidence(r: &rusqlite::Row<'_>) -> rusqlite::Result<LexicalMatch> {
    Ok(LexicalMatch {
        matched: VectorMatch {
            entity_id: r.get(0)?,
            score: r.get(1)?,
            text: r.get(4)?,
            valid_from: r.get(5)?,
            valid_to: r.get(6)?,
        },
        language: r.get(7)?,
        datatype: r.get(8)?,
        type_iri: r.get(9)?,
        graph_id: r.get(2)?,
        matched_fields: r
            .get::<_, String>(10)?
            .split(',')
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect(),
        snippet: r.get(11)?,
    })
}

impl Store {
    fn hydrate_winners(
        &self,
        expr: &str,
        winners: Vec<shared::Winner>,
    ) -> Result<Vec<LexicalMatch>> {
        if winners.is_empty() {
            return Ok(Vec::new());
        }
        // Batch::take has released its mutex. Each reader is still pinned
        // to the rank snapshot. MATCH supplies FTS token positions for the
        // exact signed document, without reranking the corpus.
        let mut stmt = self.conn.prepare(&format!(
            "SELECT f.e, ?3, f.g, lexical_fts.rowid,{EVIDENCE}
             FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid)
             WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid=?2"
        ))?;
        winners
            .into_iter()
            .map(|winner| {
                crate::time::check_request_deadline()?;
                Ok(stmt.query_row(params![expr, winner.rowid, winner.score], evidence)?)
            })
            .collect()
    }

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
            let message = if self.is_enrolled()? {
                "keyword index is not ready; this search runs on the primary file, \
                 where the index must be built before enrollment"
            } else {
                "keyword index is not ready; run bounded lexical backfill batches"
            };
            return Err(Error::InvalidValue(message.into()));
        }
        if graphs.iter().any(|g| *g != 0) && !self.lexical_index_installed()? {
            return Err(Error::InvalidValue(
                "named-graph keyword index needs an explicit bounded backfill upgrade".into(),
            ));
        }
        let expr = match_expression(query.0)?;
        let mut predicates = Vec::new();
        let expr = if let Some(fields) = query.1 {
            let mut columns = vec!["attributes"];
            for field in fields {
                match field.as_str() {
                    "title" => {
                        columns.push("label");
                        predicates.extend(TITLE_PREDICATES.iter().copied());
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
        let (expr, bound) = match self.rank_batch.borrow().as_ref() {
            Some(batch) if max != 0 => batch.select(&self.conn, expr, max)?,
            _ => rank_bound::select(&self.conn, expr, max)?,
        };
        let Some(expr) = expr else {
            return Ok((Vec::new(), bound));
        };
        let canonical = query.1.is_none() && valid_at.is_none() && self.entity_lexical_ready()?;
        let sql = |split: bool| {
            let filter = if query.1.is_some() {
                "lexical_fts.rowid>0 AND f.a IN (SELECT id FROM terms WHERE iri IN (SELECT value FROM json_each(?4))) AND"
            } else if canonical {
                // Canonical coverage suppresses plain assertions only within the same graph.
                "(lexical_fts.rowid<0 OR language IS NOT NULL OR datatype IS NOT NULL OR NOT EXISTS(SELECT 1 FROM entity_matches em WHERE em.entity_id=f.e AND em.graph_id=f.g)) AND"
            } else {
                ""
            };
            let active = if split { "AND rank_active(f.g)" } else { "" };
            let columns = if split {
                RANK.to_owned()
            } else {
                format!("{RANK}, {EVIDENCE}")
            };
            let stream = order::stream_sql(&columns, &format!("{filter}
                (?2 IS NULL OR lexical_fts.rowid>0) AND f.g IN (SELECT value FROM json_each(?3)) AND f.op=1 {active}
                AND ((?2 IS NULL AND f.valid_to IS NULL) OR (?2 IS NOT NULL AND f.valid_from<=?2 AND (f.valid_to IS NULL OR f.valid_to>?2)))"));
            if canonical {
                format!("WITH entity_matches AS MATERIALIZED ({ENTITY_MATCHES}) {stream}")
            } else {
                stream
            }
        };
        // The shared scan ranks the current rows of every entity, within the
        // selected fields if any. Count only rankings that could use it.
        let shareable = graphs.len() == 1 && allowed.is_none() && valid_at.is_none();
        let selected = query.1.map(|_| predicates.as_slice());
        let _counted = shareable.then(crate::metrics::search_shards::fanout::ranking);
        if shareable
            && let [graph] = graphs
            && let Some(batch) = self.rank_batch.borrow().as_ref()
            && let Some(hits) = batch.take(
                shared::Key {
                    canonical,
                    predicates: selected.map(<[_]>::to_vec),
                    expr: expr.clone(),
                    max,
                    limit,
                },
                *graph,
                |ids| {
                    self.rank_rows(
                        &sql(true),
                        &expr,
                        limit,
                        None,
                        None,
                        ids,
                        selected,
                        true,
                        |_| Ok(()),
                    )
                },
            )?
        {
            return Ok((self.hydrate_winners(&expr, hits)?, bound));
        }
        let mut hits = self.rank_rows(
            &sql(false),
            &expr,
            limit,
            valid_at,
            allowed,
            graphs,
            selected,
            false,
            evidence,
        )?;
        Ok((
            hits.remove(&0)
                .unwrap_or_default()
                .into_iter()
                .map(|hit| hit.evidence)
                .collect(),
            bound,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn rank_rows<T>(
        &self,
        sql: &str,
        expr: &str,
        limit: usize,
        valid_at: Option<&str>,
        allowed: Option<&std::collections::HashSet<String>>,
        graphs: &[i64],
        predicates: Option<&[&str]>,
        split: bool,
        read: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<shared::Hits<T>> {
        let mut buckets = shared::Hits::<T>::new();
        let closed = std::sync::Arc::new(std::sync::Mutex::new(
            std::collections::HashSet::<i64>::new(),
        ));
        struct Remove<'a>(&'a Connection);
        impl Drop for Remove<'_> {
            fn drop(&mut self) {
                let _ = self.0.remove_function("rank_active", 1);
            }
        }
        let _cleanup;
        if split {
            for &id in graphs {
                buckets.entry(id).or_default();
            }
            let done = closed.clone();
            // Stop visiting rows for a graph after draining its cutoff ties.
            self.conn.create_scalar_function(
                "rank_active",
                1,
                FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY,
                move |ctx| Ok(!done.lock().unwrap().contains(&ctx.get::<i64>(0)?)),
            )?;
            _cleanup = Remove(&self.conn);
        }
        let mut stmt = self.conn.prepare(sql)?;
        let graph_json =
            serde_json::to_string(graphs).map_err(|e| Error::InvalidValue(e.to_string()))?;
        let predicate_json =
            serde_json::to_string(&predicates).map_err(|e| Error::InvalidValue(e.to_string()))?;
        let mut rows = if predicates.is_some() {
            stmt.query(params![expr, valid_at, graph_json, predicate_json])?
        } else {
            stmt.query(params![expr, valid_at, graph_json])?
        };
        crate::metrics::search_shards::fanout::scan(split);
        #[cfg(test)]
        shared::counts::record(self.conn.path().unwrap_or_default(), split);

        use crate::search_outcome::observation::keyword::Path;
        crate::metrics::search_phases::keyword_path(if split {
            Path::Shared
        } else {
            Path::Independent
        });
        while let Some(r) = rows.next()? {
            let graph_id: i64 = r.get(2)?;
            let graph = if split { graph_id } else { 0 };
            let out = buckets.entry(graph).or_default();
            let entity_id: i64 = r.get(0)?;
            let score: f64 = r.get(1)?;
            if out.len() >= limit.max(1) && score < out.last().unwrap().score {
                if !split {
                    break;
                }
                let mut done = closed.lock().unwrap();
                done.insert(graph);
                if done.len() == graphs.len() {
                    break;
                }
                continue;
            }
            if let Some(scope) = allowed
                && !scope.contains(&self.resolve(entity_id)?)
            {
                continue;
            }
            let rowid: i64 = r.get(3)?;
            if let Some(position) = out
                .iter()
                .position(|hit| hit.entity_id == entity_id && hit.graph_id == graph_id)
            {
                let previous = &out[position];
                if score < previous.score || rowid.abs() >= previous.rowid.abs() {
                    continue;
                }
                out.remove(position);
            }
            if out.len() >= limit.max(1)
                && score == out.last().unwrap().score
                && (entity_id, graph_id)
                    > (out.last().unwrap().entity_id, out.last().unwrap().graph_id)
            {
                continue;
            }
            out.push(shared::Winner {
                entity_id,
                graph_id,
                score,
                rowid,
                evidence: read(r)?,
            });
            order::sort(out);
            out.truncate(limit.max(1));
        }
        drop(rows);
        drop(stmt);

        Ok(buckets)
    }
}
