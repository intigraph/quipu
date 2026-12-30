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
//! Large copies are split into row ranges as the single search splits them. Each
//! range keeps its own top-`k`, and the best `k` of those are the best overall.
//! A block is skipped for a query only when the bounded f32 pre-check in
//! [`super::super::pruned`] proves none of its rows can enter that query's
//! top-`k`, so skipping changes no reported score, entity or tie.
use super::super::pruned::{Query, merge};
use super::{BLOCK, Snapshot};
use crate::{Error, Result, Store};

/// Each query's ranked `(entity_id, score)`, or `None` to scan `SQLite`.
type Tops = Option<Vec<Vec<(i64, f64)>>>;

impl Snapshot {
    /// Each query's top `limit` `(entity_id, score)` at or above `floor`, ties
    /// broken by scan order. `None` means the copy cannot score and the caller
    /// scans `SQLite`.
    fn top_many(&self, queries: &[&[f32]], limit: usize, floor: Option<f64>) -> Result<Tops> {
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
        let wide: Vec<Vec<f64>> = queries
            .iter()
            .map(|q| q.iter().map(|x| f64::from(*x)).collect())
            .collect();
        let parts = self.in_ranges(|start, end| {
            let ranked = queries.iter().map(|q| Query::new(q, limit, floor));
            self.top_range(ranked.zip(&wide).collect(), start, end)
        })?;
        let mut by_query: Vec<Vec<Query<'_>>> = queries.iter().map(|_| Vec::new()).collect();
        for part in parts {
            for (ranges, range) in by_query.iter_mut().zip(part) {
                ranges.push(range);
            }
        }
        Ok(Some(
            by_query
                .into_iter()
                .map(|ranges| merge(ranges, limit))
                .collect(),
        ))
    }

    /// Rank the live rows `start..end` (a `BLOCK`-aligned `start`).
    fn top_range<'q>(
        &self,
        mut ranked: Vec<(Query<'q>, &Vec<f64>)>,
        start: usize,
        end: usize,
    ) -> Result<Vec<Query<'q>>> {
        let dims = self.dims.max(1);
        let mut wide = vec![0.0f64; dims * BLOCK];
        let mut wanted = vec![false; ranked.len()];
        for (block_index, block) in self.data[start * dims..end * dims]
            .chunks(dims * BLOCK)
            .enumerate()
        {
            if block_index.is_multiple_of(256) {
                crate::time::check_request_deadline()?;
            }
            let base = start + block_index * BLOCK;
            let count = block.len() / dims;
            // Rows are in scan order, so a live row's index breaks its ties.
            let live = &self.live[base..base + count];
            // A query takes the block's exact pass only when some live row
            // in it may still reach that query's top-k (see `pruned`).
            for ((query, _), want) in ranked.iter().zip(wanted.iter_mut()) {
                *want = live.iter().enumerate().any(|(offset, live)| {
                    *live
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
                for (offset, _) in live.iter().enumerate().filter(|(_, live)| **live) {
                    let denominator = query.norm() * self.norms[base + offset];
                    let score = if denominator == 0.0 {
                        0.0
                    } else {
                        dots[offset] / denominator
                    };
                    query.offer(score, base + offset, self.rows[base + offset].entity_id);
                }
            }
        }
        Ok(ranked.into_iter().map(|(query, _)| query).collect())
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
    /// Each query's top `limit` current `(entity_id, score)` at or above
    /// `floor` from the shared copy, equal to the batched `SQLite` scan's. `None` means scan `SQLite`.
    pub(in crate::vector) fn cached_current_tops(
        &self,
        queries: &[&[f32]],
        limit: usize,
        floor: Option<f64>,
    ) -> Result<Tops> {
        self.with_current_copy(|snapshot| snapshot.top_many(queries, limit, floor))
    }
}

#[cfg(test)]
#[path = "current_cache_batch_tests.rs"]
mod tests;
