//! Which shared columns a reference hash join buckets on.
//!
//! `join_rows` used to bucket on the first shared column its first left row
//! happened to yield. A row is a hash map with a per-process seed, so the same
//! query over the same store bucketed on `?e` in one server process and on
//! `?type` in the next. `VALUES ?type { <A> <B> } ?e a ?type` shares both:
//! `?e` names about one right row, `?type` names every entity of that type, so
//! the second choice compared nearly every pair of rows.
//!
//! The key is now a function of the rows alone. Columns that hold a reference
//! in every row of both sides are all used together, which can never offer
//! more pairs than any one of them. A column some rows leave unbound (a UNION
//! arm) cannot join that set without turning those rows into wildcards, so it
//! competes on its own, by exact pair count.
//!
//! A key only narrows the pairs that are tried. `merge_bindings` still decides
//! each one, so a hash collision costs a comparison and never an answer.

use std::collections::HashMap;

use crate::error::Result;
use crate::types::Value;

use super::pattern_util::check_eval_budget;
use super::{Bindings, TemporalContext};

pub(super) struct JoinKey<'a>(Vec<&'a str>);

impl<'a> JoinKey<'a> {
    /// The key offering the fewest pairs, or `None` when the first rows share
    /// no reference column. Linear in the rows, and inside the query budget.
    pub(super) fn choose(
        left: &'a [Bindings],
        right: &[Bindings],
        ctx: &TemporalContext,
    ) -> Result<Option<Self>> {
        let (Some(first), Some(other)) = (left.first(), right.first()) else {
            return Ok(None);
        };
        let mut shared: Vec<&str> = first
            .keys()
            .map(String::as_str)
            // Federation labels are overwritten by a merge, never compared.
            .filter(|key| !matches!(*key, "_provider" | "_trust" | "_freshness"))
            .filter(|key| is_reference(first, key) && is_reference(other, key))
            .collect();
        shared.sort_unstable();

        let mut always = shared.clone();
        for (i, row) in left.iter().chain(right).enumerate() {
            check_eval_budget(ctx, i, 0)?;
            always.retain(|key| is_reference(row, key));
        }
        let mut candidates: Vec<Self> = shared
            .iter()
            .filter(|key| !always.contains(key))
            .map(|key| Self(vec![key]))
            .collect();
        if !always.is_empty() {
            candidates.insert(0, Self(always));
        }
        if candidates.len() < 2 {
            return Ok(candidates.pop());
        }
        let mut best: Option<(usize, Self)> = None;
        for candidate in candidates {
            let pairs = candidate.pairs(left, right, ctx)?;
            if best.as_ref().is_none_or(|(fewest, _)| pairs < *fewest) {
                best = Some((pairs, candidate));
            }
        }
        Ok(best.map(|(_, key)| key))
    }

    /// This row's bucket, or `None` when a key column holds no reference and
    /// the row must meet every row of the other side.
    pub(super) fn bucket(&self, row: &Bindings) -> Option<u64> {
        self.0
            .iter()
            .try_fold(0u64, |hash, key| match row.get(*key) {
                Some(Value::Ref(id)) => Some(
                    hash.rotate_left(21).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ id.cast_unsigned(),
                ),
                _ => None,
            })
    }

    /// Exactly how many pairs a join on this key would try.
    fn pairs(&self, left: &[Bindings], right: &[Bindings], ctx: &TemporalContext) -> Result<usize> {
        let mut sizes = HashMap::<u64, usize>::new();
        let mut unbound = 0usize;
        for (i, row) in right.iter().enumerate() {
            check_eval_budget(ctx, i, 0)?;
            match self.bucket(row) {
                Some(bucket) => *sizes.entry(bucket).or_default() += 1,
                None => unbound += 1,
            }
        }
        let mut pairs = 0usize;
        for (i, row) in left.iter().enumerate() {
            check_eval_budget(ctx, i, 0)?;
            pairs = pairs.saturating_add(match self.bucket(row) {
                Some(bucket) => sizes.get(&bucket).copied().unwrap_or(0) + unbound,
                None => right.len(),
            });
        }
        Ok(pairs)
    }
}

fn is_reference(row: &Bindings, key: &str) -> bool {
    matches!(row.get(key), Some(Value::Ref(_)))
}
