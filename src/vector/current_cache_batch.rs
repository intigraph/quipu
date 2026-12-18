//! Several queries ranked in one pass over the shared copy.
//!
//! Entity resolution searches once per node of an episode. The batched `SQLite`
//! scan already visits the table once for all of them, but it still decodes
//! every current blob from `SQLite` on every write: on a production-size store
//! that read, not the scoring, was most of the reader's vector-match time. This
//! ranks the same queries against the in-memory copy the single search uses.
//!
//! **Exactness.** Each `(query, row)` score uses the same f64 operations in the
//! same order as the `SQLite` batch scan, and rows are visited in the same scan
//! order, so the bounded top-`k` keeps the same entities, scores and tie order.
//! A block is skipped for a query only when the bounded f32 pre-check in
//! [`super::super::pruned`] proves none of its rows can enter that query's
//! top-`k`, so skipping changes no reported score, entity or tie.
use super::super::VectorMatch;
use super::super::pruned::Query;
use super::{BLOCK, Snapshot};
use crate::{Error, Result, Store};

/// Each query's ranked `(entity_id, score)`, or `None` to scan `SQLite`.
type Tops = Option<Vec<Vec<(i64, f64)>>>;

impl Snapshot {
    /// Each query's top `limit` `(entity_id, score)`, ties broken by scan order.
    /// `None` means the copy cannot score and the caller scans `SQLite`.
    fn top_many(&self, queries: &[&[f32]], limit: usize) -> Result<Tops> {
        if !self.usable {
            return Ok(None);
        }
        if let Some(first) = self.rows.iter().zip(&self.live).find(|(_, l)| **l)
            && let Some(query) = queries.iter().find(|q| q.len() != self.dims)
        {
            return Err(Error::Store(format!(
                "embedding dimension mismatch: query has {} dims but the stored \
                 vector for entity {} has {} — re-embed after changing the \
                 embedding model/dimension",
                query.len(),
                first.0.entity_id,
                self.dims
            )));
        }
        let mut ranked: Vec<(Query<'_>, Vec<f64>)> = queries
            .iter()
            .map(|q| {
                (
                    Query::new(q, limit),
                    q.iter().map(|x| f64::from(*x)).collect(),
                )
            })
            .collect();
        let dims = self.dims.max(1);
        let mut seq = 0usize;
        let mut wide = vec![0.0f64; dims * BLOCK];
        let mut wanted = vec![false; ranked.len()];
        for (block_index, block) in self.data.chunks(dims * BLOCK).enumerate() {
            if block_index.is_multiple_of(256) {
                crate::time::check_request_deadline()?;
            }
            let base = block_index * BLOCK;
            let count = block.len() / dims;
            // Scan order among live rows, as the `SQLite` scan numbers them.
            let mut seqs = [None; BLOCK];
            for (offset, slot) in seqs.iter_mut().enumerate().take(count) {
                if self.live[base + offset] {
                    *slot = Some(seq);
                    seq += 1;
                }
            }
            // A query takes the block's exact pass only when some live row
            // in it may still reach that query's top-k (see `pruned`).
            for ((query, _), want) in ranked.iter().zip(wanted.iter_mut()) {
                *want = seqs.iter().enumerate().take(count).any(|(offset, slot)| {
                    slot.is_some()
                        && query.may_rank(
                            &block[offset * dims..(offset + 1) * dims],
                            self.norms[base + offset],
                        )
                });
            }
            if !wanted.contains(&true) {
                continue;
            }
            widen(block, dims, &mut wide);
            for ((query, query64), _) in ranked.iter_mut().zip(&wanted).filter(|(_, w)| **w) {
                let dots = block_dots(query64, &wide);
                for (offset, slot) in seqs.iter().enumerate().take(count) {
                    let Some(seq) = *slot else { continue };
                    let denominator = query.norm() * self.norms[base + offset];
                    let score = if denominator == 0.0 {
                        0.0
                    } else {
                        dots[offset] / denominator
                    };
                    query
                        .top
                        .offer(score, seq, self.rows[base + offset].entity_id);
                }
            }
        }
        Ok(Some(
            ranked
                .into_iter()
                .map(|(query, _)| query.top.into_sorted())
                .collect(),
        ))
    }
}

/// The block's rows as f64, dimension-major (`wide[d * BLOCK + r]`), so every
/// query reuses one exact conversion; rows past the block's end stay zero.
fn widen(block: &[f32], dims: usize, wide: &mut [f64]) {
    wide.fill(0.0);
    for (r, row) in block.chunks(dims).enumerate() {
        for (d, y) in row.iter().enumerate() {
            wide[d * BLOCK + r] = f64::from(*y);
        }
    }
}

/// Each row's dot product with `query64`, every sum taken sequentially over
/// the dimensions as `cosine_with_norms` takes it.
fn block_dots(query64: &[f64], wide: &[f64]) -> [f64; BLOCK] {
    let mut dots = [0.0f64; BLOCK];
    for (x, column) in query64.iter().zip(wide.as_chunks::<BLOCK>().0) {
        for (dot, y) in dots.iter_mut().zip(column) {
            *dot += x * y;
        }
    }
    dots
}

impl Store {
    /// Each query's top `limit` current `(entity_id, score)` from the shared
    /// copy, equal to the batched `SQLite` scan's. `None` means scan `SQLite`.
    pub(in crate::vector) fn cached_current_tops(
        &self,
        queries: &[&[f32]],
        limit: usize,
    ) -> Result<Tops> {
        self.with_current_copy(|snapshot| snapshot.top_many(queries, limit))
    }

    /// The batched search's current matches from the shared copy, ranked
    /// exactly like its `SQLite` scan. `None` means scan `SQLite`.
    pub(in crate::vector) fn cached_batch_matches(
        &self,
        queries: &[&[f32]],
        limit: usize,
    ) -> Result<Option<Vec<Vec<VectorMatch>>>> {
        let Some(tops) = self.cached_current_tops(queries, limit)? else {
            return Ok(None);
        };
        let _metadata = crate::search_trace::phase(crate::search_trace::Phase::Metadata);
        tops.into_iter()
            .map(|top| {
                crate::time::check_request_deadline()?;
                self.fetch_vector_matches(top, None)
            })
            .collect::<Result<_>>()
            .map(Some)
    }
}

#[cfg(test)]
#[path = "current_cache_batch_tests.rs"]
mod tests;
