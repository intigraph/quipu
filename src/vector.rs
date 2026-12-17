//! Vector search over entity embeddings.
//!
//! The [`KnowledgeVectorStore`] trait abstracts vector operations so callers are
//! decoupled from the underlying backend (`SQLite`, `LanceDB`, etc.).
//!
//! The default implementation stores f32 blobs in a `SQLite` `vectors` table
//! alongside temporal metadata. Search uses brute-force cosine similarity —
//! fast enough for the <1M fact target. The embedding function is
//! caller-provided, so Bobbin can supply its ONNX pipeline when Quipu is used
//! as a subsystem.

use rusqlite::{OptionalExtension, params};

use crate::error::Result;
use crate::store::Store;

mod compact;
mod current_cache;
mod history;
pub(crate) mod members;
mod probe_sql;
mod refresh_cursor;
mod request_ranking;
mod retention;
mod schema;
mod scoped;
mod scoring;
pub(crate) use request_ranking::RequestRanking;

pub(crate) use schema::VECTORS_SQL;

/// A vector search result.
#[derive(Debug, Clone)]
pub struct VectorMatch {
    pub entity_id: i64,
    pub text: String,
    pub score: f64,
    pub valid_from: String,
    pub valid_to: Option<String>,
}

/// Trait abstracting vector storage backends (`SQLite`, `LanceDB`, etc.).
pub trait KnowledgeVectorStore {
    /// Store an embedding for an entity.
    fn embed_entity(
        &self,
        entity_id: i64,
        text: &str,
        embedding: &[f32],
        valid_from: &str,
    ) -> Result<()>;

    /// Close an entity's embedding (set `valid_to`) when the entity is retracted.
    fn close_embedding(&self, entity_id: i64, valid_to: &str) -> Result<()>;

    /// The text an entity's CURRENT embedding was computed from, if the backend
    /// can say. Auto-embed skips an entity whose current vector was built from
    /// byte-identical text (aegis-tvlxr4). `None` means "no current vector, or
    /// this backend cannot tell", and either way the entity is embedded again,
    /// so a backend that does not override this keeps the re-embed behaviour.
    fn current_embedding_text(&self, _entity_id: i64) -> Result<Option<String>> {
        Ok(None)
    }

    /// Search for similar entities by cosine similarity.
    ///
    /// Only returns current embeddings (`valid_to` IS NULL) unless `valid_at` is set.
    fn vector_search(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>>;

    /// Several [`vector_search`](Self::vector_search)es at once, one result per
    /// query, each identical to searching that query alone.
    ///
    /// Entity resolution runs one search per node of an episode. On the built-in
    /// `SQLite` backend each search is a brute-force scan of every stored vector,
    /// so a 20-node episode read the whole vector table 20 times under the writer
    /// lock (aegis-nmuwsi). That backend overrides this with ONE scan scoring
    /// every query; this default keeps every other backend's behaviour unchanged.
    fn vector_search_batch(
        &self,
        queries: &[&[f32]],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<Vec<VectorMatch>>> {
        queries
            .iter()
            .map(|query| self.vector_search(query, limit, valid_at))
            .collect()
    }

    /// Search with an optional predicate pushdown filter.
    ///
    /// The `filter` is a SQL-like WHERE clause fragment (e.g.
    /// `entity_type = 'Person'`). Backends that support predicate pushdown
    /// (`LanceDB`) apply it during ANN search; others oversample and let the
    /// caller post-filter.
    fn vector_search_filtered(
        &self,
        query: &[f32],
        limit: usize,
        filter: Option<&str>,
        valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>> {
        // Default: ignore filter, oversample to give callers room to post-filter.
        // Uses the shared oversample factor (hq-gkd) so this matches the
        // search-layer config default instead of a divergent inline literal.
        let oversample = if filter.is_some() {
            limit.saturating_mul(crate::config::DEFAULT_OVERSAMPLE_FACTOR)
        } else {
            limit
        };
        self.vector_search(query, oversample, valid_at)
    }

    /// Search, keeping only entities `keep` admits, and return up to `limit`
    /// of them. The built-in SQLite backend applies `keep` while walking the
    /// full ranking, so a small scope is never starved. This default
    /// oversamples and post-filters, which is best-effort only: a scope much
    /// smaller than the store can still come back short.
    fn vector_search_where(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        keep: &mut dyn FnMut(i64) -> Result<bool>,
    ) -> Result<Vec<VectorMatch>> {
        let oversample = limit.saturating_mul(crate::config::DEFAULT_OVERSAMPLE_FACTOR);
        let mut kept = Vec::with_capacity(limit);
        for m in self.vector_search(query, oversample, valid_at)? {
            if kept.len() >= limit {
                break;
            }
            if keep(m.entity_id)? {
                kept.push(m);
            }
        }
        Ok(kept)
    }

    /// [`vector_search_where`](Self::vector_search_where) restricted to
    /// `members`, a scope the caller already holds. The SQLite backend reads
    /// only those entities' vectors, so the cost follows the scope's size.
    fn vector_search_among(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        members: &std::collections::HashSet<i64>,
        keep: &mut dyn FnMut(i64) -> Result<bool>,
    ) -> Result<Vec<VectorMatch>> {
        let mut both = |id| Ok(members.contains(&id) && keep(id)?);
        self.vector_search_where(query, limit, valid_at, &mut both)
    }

    /// Return the number of current embeddings.
    fn vector_count(&self) -> Result<usize>;

    /// Full-text search over entity text using Tantivy BM25 (when available).
    ///
    /// Returns ranked results by BM25 relevance score. Backends without an FTS
    /// index return an empty vec, signaling the caller to fall back to SPARQL.
    fn text_search(
        &self,
        _query: &str,
        _limit: usize,
        _valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>> {
        Ok(vec![])
    }

    /// Ensure a full-text search index exists on the `text` column.
    ///
    /// No-op for backends that don't support FTS (e.g. `SQLite` vectors table).
    fn ensure_fts_index(&self) -> Result<()> {
        Ok(())
    }
}

// ── SQLite implementation ─────────────────────────────────────────

impl KnowledgeVectorStore for Store {
    fn text_search(
        &self,
        query: &str,
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>> {
        if self.search_config().keyword {
            self.keyword_search(query, limit, valid_at, None)
        } else {
            Ok(vec![])
        }
    }

    fn ensure_fts_index(&self) -> Result<()> {
        if self.search_config().keyword {
            self.initialize_lexical_index()?;
        }
        Ok(())
    }
    fn embed_entity(
        &self,
        entity_id: i64,
        text: &str,
        embedding: &[f32],
        valid_from: &str,
    ) -> Result<()> {
        let blob = f32_slice_to_bytes(embedding);
        self.conn.execute(
            "INSERT OR REPLACE INTO vectors (entity_id, text, embedding, valid_from, valid_to) \
             VALUES (?1, ?2, ?3, ?4, NULL)",
            params![entity_id, text, blob, valid_from],
        )?;
        Ok(())
    }

    fn close_embedding(&self, entity_id: i64, valid_to: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE vectors SET valid_to = ?1 WHERE entity_id = ?2 AND valid_to IS NULL",
            params![valid_to, entity_id],
        )?;
        Ok(())
    }

    fn current_embedding_text(&self, entity_id: i64) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT text FROM vectors WHERE entity_id = ?1 AND valid_to IS NULL \
             ORDER BY valid_from DESC LIMIT 1",
        )?;
        Ok(stmt
            .query_row(params![entity_id], |row| row.get(0))
            .optional()?)
    }

    fn vector_search(
        &self,
        query_embedding: &[f32],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<VectorMatch>> {
        self.scan_vectors(query_embedding, limit, valid_at, None, None)
    }

    fn vector_search_where(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        keep: &mut dyn FnMut(i64) -> Result<bool>,
    ) -> Result<Vec<VectorMatch>> {
        self.scan_vectors(query, limit, valid_at, None, Some(keep))
    }

    fn vector_search_among(
        &self,
        query: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        members: &std::collections::HashSet<i64>,
        keep: &mut dyn FnMut(i64) -> Result<bool>,
    ) -> Result<Vec<VectorMatch>> {
        self.scan_members(query, limit, valid_at, members, keep)
    }

    fn vector_search_batch(
        &self,
        queries: &[&[f32]],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<Vec<VectorMatch>>> {
        self.scan_vectors_batch(queries, limit, valid_at)
    }

    fn vector_count(&self) -> Result<usize> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM vectors WHERE valid_to IS NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}

impl Store {
    /// Brute-force cosine scan over current (or `valid_at`) vectors, returning
    /// the top `limit` entities, optionally only those `keep` admits.
    fn scan_vectors(
        &self,
        query_embedding: &[f32],
        limit: usize,
        valid_at: Option<&str>,
        members: Option<&std::collections::HashSet<i64>>,
        keep: Option<&mut dyn FnMut(i64) -> Result<bool>>,
    ) -> Result<Vec<VectorMatch>> {
        self.ensure_vector_history_at(valid_at)?;
        // Score WITHOUT loading the `text` column. This is a
        // brute-force scan over eligible vectors; for a ~150k-entity store the text
        // of every entity dwarfs the vectors, and the old code materialized a
        // `VectorMatch { text, .. }` for ALL of them before truncating to top-K —
        // holding the whole store's text in RAM per search (the measured ~12GB
        // glibc-retained balloon). Keep only (entity_id, score) while scanning
        // (~16B/row); the embedding blob is transient per row; text + validity
        // are fetched below for just the `limit` survivors.
        // Opt-in compact mirror of the current rows (see `compact`); a temporal
        // search, or a store without a complete mirror, reads `vectors`.
        let compact = valid_at.is_none() && self.compact_vectors_active()?;
        let sql = if valid_at.is_some() {
            "SELECT entity_id, embedding FROM vectors \
             WHERE valid_from <= ?1 AND (valid_to IS NULL OR valid_to > ?1)"
        } else if compact {
            compact::SCAN_SQL
        } else {
            "SELECT entity_id, embedding, rowid FROM vectors WHERE valid_to IS NULL"
        };

        let scan = |mut reuse: Option<&mut request_ranking::Scores>| {
            let scan_trace = crate::search_trace::phase(crate::search_trace::Phase::Scan);
            let cached = match valid_at {
                None => {
                    self.cached_current_scores(query_embedding, members, reuse.as_deref_mut())?
                }
                Some(_) => None,
            };
            let scored = match cached {
                Some(scored) => scored,
                None => self.score_vector_rows(sql, query_embedding, valid_at, members, reuse)?,
            };
            drop(scan_trace);
            Ok(scored)
        };
        let mut ranked = match self.request_ranking.upgrade() {
            Some(shared) if valid_at.is_none() && !compact => {
                shared.score(self, query_embedding, scan)?
            }
            _ => scan(None)?,
        };
        let sort_trace = crate::search_trace::phase(crate::search_trace::Phase::Sort);
        if compact {
            compact::rank(&mut ranked);
        } else {
            ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        }
        let mut scored = Vec::with_capacity(limit.min(ranked.len()));
        let mut keep = keep;
        for (entity_id, score) in ranked {
            if scored.len() >= limit {
                break;
            }
            if let Some(predicate) = keep.as_mut()
                && !predicate(entity_id)?
            {
                continue;
            }
            scored.push((entity_id, score));
        }
        drop(sort_trace);
        let _metadata_trace = crate::search_trace::phase(crate::search_trace::Phase::Metadata);
        self.fetch_vector_matches(scored, valid_at)
    }

    /// Score eligible rows in the order `sql` visits them.
    fn score_vector_rows(
        &self,
        sql: &str,
        query_embedding: &[f32],
        valid_at: Option<&str>,
        members: Option<&std::collections::HashSet<i64>>,
        mut reuse: Option<&mut request_ranking::Scores>,
    ) -> Result<Vec<(i64, f64)>> {
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = if let Some(vt) = valid_at {
            stmt.query(params![vt])?
        } else {
            stmt.query([])?
        };

        let query_norm = squared_norm(query_embedding).sqrt();
        let mut scored: Vec<(i64, f64)> = Vec::new();
        while let Some(row) = rows.next()? {
            let entity_id: i64 = row.get(0)?;
            if members.is_some_and(|set| !set.contains(&entity_id)) {
                continue;
            }
            let entry = if let Some(scores) = reuse.as_deref_mut() {
                match scores.entry(row.get(2)?) {
                    std::collections::hash_map::Entry::Occupied(hit) => {
                        scored.push((entity_id, *hit.get()));
                        continue;
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => Some(entry),
                }
            } else {
                None
            };
            let value = row.get_ref(1)?;
            let blob = value.as_blob().map_err(|_| {
                rusqlite::Error::InvalidColumnType(1, "embedding".into(), value.data_type())
            })?;
            let dimensions = blob.len() / 4;
            // Fail loud on a dimension mismatch instead of silently scoring 0.0
            // (hq-7v0): a stored vector whose dim ≠ the query/provider dim means
            // the embedding model or dimension changed without a re-embed, and
            // every cosine would be a meaningless 0.0.
            if dimensions != 0 && dimensions != query_embedding.len() {
                return Err(crate::Error::Store(format!(
                    "embedding dimension mismatch: query has {} dims but the stored \
                     vector for entity {} has {} — re-embed after changing the \
                     embedding model/dimension",
                    query_embedding.len(),
                    entity_id,
                    dimensions
                )));
            }
            members::count_scored(entity_id);
            let score = scoring::cosine_bytes(query_embedding, blob, query_norm);
            if let Some(entry) = entry {
                entry.insert(score);
            }
            scored.push((entity_id, score));
        }
        Ok(scored)
    }

    /// One brute-force scan scoring every query; result `i` equals
    /// `scan_vectors(queries[i], limit, valid_at, None, None)`.
    ///
    /// Each query keeps a bounded top-`limit` instead of a score per row, and the
    /// survivors are ordered by score descending with scan order breaking ties,
    /// which is what the stable sort-then-truncate in `scan_vectors` yields.
    fn scan_vectors_batch(
        &self,
        queries: &[&[f32]],
        limit: usize,
        valid_at: Option<&str>,
    ) -> Result<Vec<Vec<VectorMatch>>> {
        self.ensure_vector_history_at(valid_at)?;
        crate::time::check_request_deadline()?;
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let sql = if valid_at.is_some() {
            "SELECT entity_id, embedding FROM vectors \
             WHERE valid_from <= ?1 AND (valid_to IS NULL OR valid_to > ?1)"
        } else {
            "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL"
        };
        let scan_trace = crate::search_trace::phase(crate::search_trace::Phase::Scan);
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = if let Some(vt) = valid_at {
            stmt.query(params![vt])?
        } else {
            stmt.query([])?
        };

        let mut tops: Vec<TopK> = queries.iter().map(|_| TopK::new(limit)).collect();
        // Each query's squared norm once, not once per stored row.
        let query_norms: Vec<f64> = queries.iter().map(|q| squared_norm(q)).collect();
        let mut seq = 0usize;
        while let Some(row) = rows.next()? {
            // The scan is the long phase of a write's resolution pass; honour the
            // request deadline inside it, not only around it (aegis-xi0).
            if seq.is_multiple_of(64) {
                crate::time::check_request_deadline()?;
            }
            let entity_id: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            let stored = bytes_to_f32_slice(&blob);
            // The stored vector's squared norm once per row, not once per query.
            let stored_norm = squared_norm(&stored);
            for (query_index, ((query, top), query_norm)) in queries
                .iter()
                .zip(tops.iter_mut())
                .zip(query_norms.iter())
                .enumerate()
            {
                if query_index.is_multiple_of(16) {
                    crate::time::check_request_deadline()?;
                }
                if !stored.is_empty() && stored.len() != query.len() {
                    return Err(crate::Error::Store(format!(
                        "embedding dimension mismatch: query has {} dims but the stored \
                         vector for entity {} has {} — re-embed after changing the \
                         embedding model/dimension",
                        query.len(),
                        entity_id,
                        stored.len()
                    )));
                }
                top.offer(
                    cosine_with_norms(query, &stored, *query_norm, stored_norm),
                    seq,
                    entity_id,
                );
            }
            seq += 1;
        }
        drop(scan_trace);

        let _metadata_trace = crate::search_trace::phase(crate::search_trace::Phase::Metadata);
        tops.into_iter()
            .map(|top| {
                crate::time::check_request_deadline()?;
                let matches = self.fetch_vector_matches(top.into_sorted(), valid_at)?;
                crate::time::check_request_deadline()?;
                Ok(matches)
            })
            .collect()
    }

    /// Return a reference to this store's vector backend.
    ///
    /// Priority: external delegate > local backend (`LanceDB`) > built-in `SQLite`.
    pub fn vector_store(&self) -> &dyn KnowledgeVectorStore {
        if let Some(ref delegate) = self.vector_delegate {
            delegate
        } else if let Some(ref backend) = self.local_vector_backend {
            backend.as_ref()
        } else {
            self
        }
    }
}

// ── Embedding math ─────────────────────────────────────────────────

pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let x = *x as f64;
        let y = *y as f64;
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}

/// Sum of squares in f64, accumulated in the same order as [`cosine_similarity`].
fn squared_norm(v: &[f32]) -> f64 {
    let mut sum = 0.0f64;
    for x in v {
        let x = f64::from(*x);
        sum += x * x;
    }
    sum
}

/// [`cosine_similarity`] given both squared norms precomputed by
/// [`squared_norm`]: the dot product, sums and `sqrt`s are taken in the same
/// order, so the result is bit-identical.
fn cosine_with_norms(a: &[f32], b: &[f32], norm_a: f64, norm_b: f64) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += f64::from(*x) * f64::from(*y);
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}

pub(crate) fn f32_slice_to_bytes(data: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() * 4);
    for f in data {
        bytes.extend_from_slice(&f.to_le_bytes());
    }
    bytes
}

pub(crate) fn bytes_to_f32_slice(data: &[u8]) -> Vec<f32> {
    let (chunks, _) = data.as_chunks::<4>();
    chunks
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

/// Bounded top-`k` by score, ties broken by scan order (earlier wins).
///
/// Equivalent to collecting every `(score, seq)`, stable-sorting by score
/// descending and truncating to `k`, without holding a score per stored row.
struct TopK {
    k: usize,
    items: Vec<(f64, usize, i64)>,
    worst: usize,
}

impl TopK {
    fn new(k: usize) -> Self {
        Self {
            k,
            items: Vec::with_capacity(k),
            worst: 0,
        }
    }

    /// Whether `a` ranks ahead of `b`: higher score, or equal score seen first.
    fn ahead(a: (f64, usize), b: (f64, usize)) -> bool {
        match a.0.partial_cmp(&b.0) {
            Some(std::cmp::Ordering::Greater) => true,
            Some(std::cmp::Ordering::Less) => false,
            _ => a.1 < b.1,
        }
    }

    fn offer(&mut self, score: f64, seq: usize, entity_id: i64) {
        if self.k == 0 {
            return;
        }
        if self.items.len() < self.k {
            self.items.push((score, seq, entity_id));
            if self.items.len() == self.k {
                self.recompute_worst();
            }
            return;
        }
        let w = self.items[self.worst];
        if Self::ahead((score, seq), (w.0, w.1)) {
            self.items[self.worst] = (score, seq, entity_id);
            self.recompute_worst();
        }
    }

    fn recompute_worst(&mut self) {
        let mut worst = 0;
        for i in 1..self.items.len() {
            let (a, b) = (self.items[i], self.items[worst]);
            if Self::ahead((b.0, b.1), (a.0, a.1)) {
                worst = i;
            }
        }
        self.worst = worst;
    }

    fn into_sorted(mut self) -> Vec<(i64, f64)> {
        self.items.sort_by(|a, b| {
            if Self::ahead((a.0, a.1), (b.0, b.1)) {
                std::cmp::Ordering::Less
            } else if Self::ahead((b.0, b.1), (a.0, a.1)) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
        self.items
            .into_iter()
            .map(|(score, _, id)| (id, score))
            .collect()
    }
}

#[cfg(test)]
mod tests;
