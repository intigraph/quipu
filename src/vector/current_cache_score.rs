//! Scoring the shared copy for one query, split across a few threads. The
//! batched ranking uses the same split.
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
//! **Minimum score.** A caller that drops scores below a minimum passes it as
//! `floor`. A block is then scored only when the f32 pre-check in
//! [`super::super::pruned`] cannot prove all its live rows to be below it, and
//! only rows that reach it are returned.
//!
//! **Deadline.** The request deadline is thread-local, so each worker carries
//! the caller's into its own range.
use std::num::NonZeroUsize;

use super::super::pruned::Precheck;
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

/// One query as every range scores it.
struct Scan<'a> {
    query64: Vec<f64>,
    norm: f64,
    /// The minimum wanted score, and the check that rules rows out against it.
    floor: Option<(f64, Precheck<'a>)>,
}

impl Snapshot {
    /// Every live row's `(entity_id, score)`, in `rowid` order, without the
    /// rows below `floor`.
    pub(super) fn score(&self, query: &[f32], floor: Option<f64>) -> Result<Option<Scores>> {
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
        let scan = Scan {
            query64: query.iter().map(|x| f64::from(*x)).collect(),
            norm: squared_norm(query).sqrt(),
            floor: floor.map(|floor| (floor, Precheck::new(query))),
        };
        let parts = self.in_ranges(|start, end| self.score_range(&scan, start, end))?;
        let mut out = Vec::with_capacity(if floor.is_some() {
            0
        } else {
            self.rows.len() - self.dead
        });
        for part in parts {
            out.extend(part);
        }
        members::count_scored_rows(out.len());
        Ok(Some(out))
    }

    /// `work` over contiguous [`BLOCK`]-aligned row ranges covering the copy, on
    /// a few threads when it is large. Results are in row order.
    pub(super) fn in_ranges<T: Send>(
        &self,
        work: impl Fn(usize, usize) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        let total = self.rows.len();
        let threads = thread_count(total - self.dead);
        let per = total.div_ceil(threads).next_multiple_of(BLOCK);
        let ranges: Vec<(usize, usize)> = (0..total)
            .step_by(per.max(BLOCK))
            .map(|start| (start, (start + per).min(total)))
            .collect();
        let deadline = crate::time::request_deadline();
        let work = &work;
        std::thread::scope(|scope| {
            let spawned: Vec<_> = ranges
                .iter()
                .skip(1)
                .map(|&(start, end)| {
                    let worker = std::thread::Builder::new()
                        .name("quipu-vector-score".into())
                        .spawn_scoped(scope, move || {
                            let _deadline = crate::time::set_request_deadline(deadline);
                            work(start, end)
                        });
                    (start, end, worker.ok())
                })
                .collect();
            let head = ranges.first().map(|&(start, end)| work(start, end));
            head.into_iter()
                .chain(spawned.into_iter().map(|(start, end, worker)| {
                    match worker {
                        Some(handle) => handle
                            .join()
                            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                        // A thread that could not start: do its range here.
                        None => work(start, end),
                    }
                }))
                .collect()
        })
    }

    /// Live rows `start..end` (a `BLOCK`-aligned `start`) with their scores.
    fn score_range(&self, scan: &Scan<'_>, start: usize, end: usize) -> Result<Scores> {
        let dims = self.dims;
        let finish = |dot: f64, norm: f64| {
            let denominator = scan.norm * norm;
            if denominator == 0.0 {
                0.0
            } else {
                dot / denominator
            }
        };
        let mut out = Vec::with_capacity(if scan.floor.is_some() { 0 } else { end - start });
        for (block_index, block) in self.data[start * dims..end * dims]
            .chunks(dims * BLOCK)
            .enumerate()
        {
            if block_index.is_multiple_of(256) {
                crate::time::check_request_deadline()?;
            }
            let base = start + block_index * BLOCK;
            if let Some((floor, check)) = &scan.floor
                && !block.chunks(dims).enumerate().any(|(offset, row)| {
                    let index = base + offset;
                    self.live[index] && check.may_reach(row, self.norms[index], *floor)
                })
            {
                continue;
            }
            let mut dots = [0.0f64; BLOCK];
            if block.len() == dims * BLOCK {
                let rows: [&[f32]; BLOCK] =
                    std::array::from_fn(|r| &block[r * dims..(r + 1) * dims]);
                for (d, x) in scan.query64.iter().enumerate() {
                    for (dot, row) in dots.iter_mut().zip(&rows) {
                        *dot += x * f64::from(row[d]);
                    }
                }
            } else {
                for (dot, row) in dots.iter_mut().zip(block.chunks(dims)) {
                    for (x, y) in scan.query64.iter().zip(row) {
                        *dot += x * f64::from(*y);
                    }
                }
            }
            let count = block.len() / dims;
            for (offset, dot) in dots.iter().enumerate().take(count) {
                let index = base + offset;
                if !self.live[index] {
                    continue;
                }
                let score = finish(*dot, self.norms[index]);
                if scan.floor.as_ref().is_none_or(|(floor, _)| score >= *floor) {
                    out.push((self.rows[index].entity_id, score));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "current_cache_score_tests.rs"]
mod tests;
