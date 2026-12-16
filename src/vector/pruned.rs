//! Exact batched top-k with a bounded single-precision pre-check.
//!
//! Episode resolution scores every node against every current vector. The
//! exact score is a sequential f64 dot product, which cannot be reordered
//! without changing its bits. On a store with about half a million vectors a
//! twenty-node episode spent seconds there, although almost every row ranks
//! far below each node's top-k.
//!
//! Each row is first scored with an f32 dot product in independent lanes,
//! which the compiler vectorizes. For n terms in any summation order its error
//! is at most `γ(n)·Σ|xᵢyᵢ| + n·2⁻¹⁴⁹`, where `γ(n) = n·u/(1 − n·u)` and
//! `u = 2⁻²⁴`. Cauchy–Schwarz gives `Σ|xᵢyᵢ| ≤ ‖x‖·‖y‖`, so dividing by the
//! norms bounds the cosine error by `γ(n)` plus the underflow term. The
//! margin used here is `4·n·u` plus that term, more than twice the bound.
//!
//! A row is skipped only when its upper bound is strictly below the query's
//! current k-th exact score. That k-th score only rises, and a later row with
//! an equal score loses its tie, so a skipped row could never have entered.
//! Every reported score is still the exact f64 value, and rankings, ties and
//! scores are bit-identical to scoring every row. A non-finite estimate or a
//! zero norm always takes the exact path.

/// Independent accumulators: enough for the compiler to use full SIMD width.
const LANES: usize = 16;

/// f32 dot product in [`LANES`] independent partial sums.
fn approximate_dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; LANES];
    let (a_chunks, a_tail) = a.as_chunks::<LANES>();
    let (b_chunks, b_tail) = b.as_chunks::<LANES>();
    for (x, y) in a_chunks.iter().zip(b_chunks) {
        for lane in 0..LANES {
            lanes[lane] += x[lane] * y[lane];
        }
    }
    for (lane, (x, y)) in lanes.iter_mut().zip(a_tail.iter().zip(b_tail)) {
        *lane += x * y;
    }
    lanes.iter().sum()
}

/// One query of a batch, with its exact norm and running top-k.
pub(super) struct Query<'a> {
    values: &'a [f32],
    /// Square root of the query's f64 squared norm, as the exact score uses.
    norm: f64,
    /// Relative part of the margin, `4·n·u`.
    relative: f64,
    pub(super) top: TopK,
}

impl<'a> Query<'a> {
    pub(super) fn new(values: &'a [f32], limit: usize) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let terms = values.len() as f64;
        Self {
            values,
            norm: super::squared_norm(values).sqrt(),
            relative: 2.0 * terms * f64::from(f32::EPSILON),
            top: TopK::new(limit),
        }
    }

    pub(super) fn values(&self) -> &[f32] {
        self.values
    }

    pub(super) fn norm(&self) -> f64 {
        self.norm
    }

    /// Whether `row` (with exact norm `row_norm`) could enter this query's
    /// top-k. `false` is a proof that it cannot; `true` means score it exactly.
    pub(super) fn may_rank(&self, row: &[f32], row_norm: f64) -> bool {
        let Some(worst) = self.top.worst_score() else {
            return self.top.has_room();
        };
        let denominator = self.norm * row_norm;
        if row.len() != self.values.len() || !(denominator > 0.0 && denominator.is_finite()) {
            return true;
        }
        let estimate = approximate_dot(self.values, row);
        if !estimate.is_finite() {
            return true;
        }
        #[allow(clippy::cast_precision_loss)]
        let underflow = self.values.len() as f64 * 2f64.powi(-149) / denominator;
        let upper = f64::from(estimate) / denominator + self.relative + underflow;
        // Only a definite `upper < worst` rejects; NaN compares as unordered.
        upper.partial_cmp(&worst) != Some(std::cmp::Ordering::Less)
    }
}

/// Bounded top-`k` by score, ties broken by scan order (earlier wins).
///
/// Equivalent to collecting every `(score, seq)`, stable-sorting by score
/// descending and truncating to `k`, without holding a score per stored row.
pub(super) struct TopK {
    k: usize,
    items: Vec<(f64, usize, i64)>,
    worst: usize,
}

impl TopK {
    pub(super) fn new(k: usize) -> Self {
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

    pub(super) fn offer(&mut self, score: f64, seq: usize, entity_id: i64) {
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

    /// The k-th best score so far, once k rows have been offered.
    pub(super) fn worst_score(&self) -> Option<f64> {
        (self.k > 0 && self.items.len() == self.k).then(|| self.items[self.worst].0)
    }

    pub(super) fn has_room(&self) -> bool {
        self.items.len() < self.k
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

    pub(super) fn into_sorted(mut self) -> Vec<(i64, f64)> {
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
#[path = "pruned_tests.rs"]
mod tests;
