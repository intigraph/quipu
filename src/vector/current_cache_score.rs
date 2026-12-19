//! Scoring the shared copy for one query, split across a few threads.
//!
//! A full-store semantic search scores every current vector. On a
//! production-size store that loop dominated the vector phase while the
//! request rate stayed far below one search per core, so the cores sat idle.
//! The copy is now cut into contiguous row ranges, each scored on its own
//! thread, and the parts are joined back in row order.
//!
//! **Exactness.** Every row keeps its own sequential f64 sum in dimension
//! order, as before, and ranges start on a [`BLOCK`] boundary, so the blocks
//! and every score are bit-identical to one thread's. Output order is `rowid`
//! order, as the ranking's tie-break requires.
//!
//! **Deadline.** The request deadline is thread-local, so each worker carries
//! the caller's into its own range.
use std::num::NonZeroUsize;

use super::super::{members, squared_norm};
use super::{BLOCK, Snapshot};
use crate::{Error, Result};

/// Live rows below which one thread scores the whole copy: a smaller scan
/// costs less than the threads would save.
const PARALLEL_MIN_ROWS: usize = 32 * 1024;
/// Most threads one search uses, so concurrent searches cannot each claim
/// every core.
const MAX_THREADS: usize = 8;

#[cfg(test)]
thread_local! {
    /// Forces the thread count on this thread (same-binary A/B and tests).
    pub(in crate::vector) static SCORE_THREADS: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn thread_count(rows: usize) -> usize {
    #[cfg(test)]
    if let Some(forced) = SCORE_THREADS.with(std::cell::Cell::get) {
        return forced.max(1);
    }
    if rows < PARALLEL_MIN_ROWS {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(MAX_THREADS)
        .min(rows / (PARALLEL_MIN_ROWS / 4))
        .max(1)
}

type Scores = Vec<(i64, f64)>;

impl Snapshot {
    /// Every live row's `(entity_id, score)`, in `rowid` order.
    pub(super) fn score(&self, query: &[f32]) -> Result<Option<Scores>> {
        if !self.usable {
            return Ok(None);
        }
        let Some(first) = self.rows.iter().zip(&self.live).find(|(_, l)| **l) else {
            return Ok(Some(Vec::new()));
        };
        if self.dims != query.len() {
            return Err(Error::Store(format!(
                "embedding dimension mismatch: query has {} dims but the stored \
                 vector for entity {} has {} — re-embed after changing the \
                 embedding model/dimension",
                query.len(),
                first.0.entity_id,
                self.dims
            )));
        }
        let query64: Vec<f64> = query.iter().map(|x| f64::from(*x)).collect();
        let query_norm = squared_norm(query).sqrt();
        let total = self.rows.len();
        let threads = thread_count(total - self.dead);
        let per = total.div_ceil(threads).next_multiple_of(BLOCK);
        let ranges: Vec<(usize, usize)> = (0..total)
            .step_by(per.max(BLOCK))
            .map(|start| (start, (start + per).min(total)))
            .collect();
        let deadline = crate::time::request_deadline();
        let (q, this) = (query64.as_slice(), self);
        let parts: Vec<Result<Scores>> = std::thread::scope(|scope| {
            let spawned: Vec<_> = ranges
                .iter()
                .skip(1)
                .map(|&(start, end)| {
                    let worker = std::thread::Builder::new()
                        .name("quipu-vector-score".into())
                        .spawn_scoped(scope, move || {
                            let _deadline = crate::time::set_request_deadline(deadline);
                            this.score_range(q, query_norm, start, end)
                        });
                    (start, end, worker.ok())
                })
                .collect();
            let head = ranges.first().map_or_else(
                || Ok(Vec::new()),
                |&(s, e)| self.score_range(q, query_norm, s, e),
            );
            std::iter::once(head)
                .chain(spawned.into_iter().map(|(start, end, worker)| {
                    match worker {
                        Some(handle) => handle
                            .join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                        // A thread that could not start: score its range here.
                        None => self.score_range(q, query_norm, start, end),
                    }
                }))
                .collect()
        });
        let mut out = Vec::with_capacity(total - self.dead);
        for part in parts {
            out.extend(part?);
        }
        members::count_scored_rows(out.len());
        Ok(Some(out))
    }

    /// Live rows `start..end` (a `BLOCK`-aligned `start`) with their scores.
    fn score_range(
        &self,
        query64: &[f64],
        query_norm: f64,
        start: usize,
        end: usize,
    ) -> Result<Scores> {
        let dims = self.dims;
        let finish = |dot: f64, norm: f64| {
            let denominator = query_norm * norm;
            if denominator == 0.0 {
                0.0
            } else {
                dot / denominator
            }
        };
        let mut out = Vec::with_capacity(end - start);
        for (block_index, block) in self.data[start * dims..end * dims]
            .chunks(dims * BLOCK)
            .enumerate()
        {
            if block_index.is_multiple_of(256) {
                crate::time::check_request_deadline()?;
            }
            let base = start + block_index * BLOCK;
            let mut dots = [0.0f64; BLOCK];
            if block.len() == dims * BLOCK {
                let rows: [&[f32]; BLOCK] =
                    std::array::from_fn(|r| &block[r * dims..(r + 1) * dims]);
                for (d, x) in query64.iter().enumerate() {
                    for (dot, row) in dots.iter_mut().zip(&rows) {
                        *dot += x * f64::from(row[d]);
                    }
                }
            } else {
                for (dot, row) in dots.iter_mut().zip(block.chunks(dims)) {
                    for (x, y) in query64.iter().zip(row) {
                        *dot += x * f64::from(*y);
                    }
                }
            }
            let count = block.len() / dims;
            for (offset, dot) in dots.iter().enumerate().take(count) {
                let index = base + offset;
                if self.live[index] {
                    out.push((self.rows[index].entity_id, finish(*dot, self.norms[index])));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "current_cache_score_tests.rs"]
mod tests;
