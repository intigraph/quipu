//! When a read model may be used at all — the applicability and affordability
//! guard.
//!
//! Split out of `read_model.rs` (aegis-niuav/CI file-size gate). These belong
//! together and apart from the index itself: `ReadModel` is the data structure,
//! while everything here answers the prior question — *may* this query be
//! answered from a resident model, and can the store *afford* to hold one.
//! `read_model_applicable` is the load-bearing scope guard; the affordability
//! checks are what it consults to decide, so separating them would have split a
//! single decision across two files.

use crate::error::Result;
use crate::store::Store;
use crate::store::read_model::ReadModel;

/// Default ceiling on a resident read model, in triples.
///
/// At the measured ~320 bytes/triple this is roughly 320 MB — generous for a
/// working graph, and a bound rather than unlimited growth on a store holding a
/// million episodes.
pub const DEFAULT_READ_MODEL_MAX_TRIPLES: usize = 1_000_000;

/// How long a graph's fact count stays good enough to judge affordability.
///
/// The count only chooses between two paths that return the same rows, so a
/// count a few minutes old decides as well as an exact one. Recounting on
/// every check did not: `read_model_applicable` runs once per evaluated BGP,
/// so a NOT EXISTS evaluated per outer row recounted per row. On a 1.7M-fact
/// board graph, past the default budget and so never resident, each count took
/// 713 ms, and a 250-item unblocked query took 20 s against 0.5 s with the read
/// model off (aegis-xdvg.3). Only a "too big" answer is reused: a graph that
/// shrinks under the budget keeps the SQL path for at most this long, while a
/// graph that fits is always counted afresh (see `read_model_affordable`).
pub const AFFORDABILITY_COUNT_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// Graph fact counts shared for the life of one query's read snapshot.
///
/// A graph that FITS the budget is never reused across queries (see
/// [`Store::read_model_affordable`]), so without this a graph that fits but is
/// not resident was counted on every check. The guard runs once per evaluated
/// BGP and per FILTER drive attempt, so an inner FILTER evaluated per outer
/// row counted the whole graph per row: 7.0 s against a 72.7 ms BGP, all of it
/// with the store held. Within one query snapshot the count cannot change —
/// the query holds one read transaction, and a write in progress disables the
/// read model before any count is consulted — so one count per graph per
/// query decides exactly as a fresh one would. Only the raw count is kept:
/// the budget is recomputed against the models resident at each check, so a
/// model built mid-query is still accounted for.
///
/// Installing over an outer snapshot starts an empty map and restores the
/// outer one on drop, so a nested query never sees or leaks counts across its
/// boundary. Driver order and every applicability condition are unchanged.
pub struct QueryCountSnapshot<'a> {
    store: &'a Store,
    outer: Option<std::collections::HashMap<i64, usize>>,
}

impl<'a> QueryCountSnapshot<'a> {
    /// Start sharing graph counts on `store` until the returned guard drops.
    #[must_use]
    pub fn install(store: &'a Store) -> Self {
        let outer = store
            .query_fact_counts
            .replace(Some(std::collections::HashMap::new()));
        Self { store, outer }
    }
}

impl Drop for QueryCountSnapshot<'_> {
    fn drop(&mut self) {
        *self.store.query_fact_counts.borrow_mut() = self.outer.take();
    }
}

/// Whether a read answered from a [`ReadModel`] would be identical to one
/// answered from SQL.
///
/// This is the guard, and it is the load-bearing half of Phase 3 — the hash
/// join is the easy part. A `ReadModel` holds **currently-valid asserted facts
/// in ONE graph**, so every dimension outside that must reach SQL instead:
///
/// - `valid_at` / `as_of_tx` — the model holds no history at all. It was built
///   from `valid_to IS NULL`, so a time-travelling query it answered would
///   return the present and call it the past.
/// - Anything but the plain ROOT default graph. A `FROM`-redefined default, a
///   named graph, or `GRAPH ?g` all read a different fact set;
///   `GraphScope::is_root_default` already exists for exactly this narrowing,
///   and carries the same warning that these paths would otherwise silently
///   read `g = 0`.
/// - `FROM NAMED` — restricts which named graphs are visible, which the model
///   does not model.
/// - A write in progress. The write-time policy guard runs queries INSIDE the
///   open savepoint, against rows that are staged but not committed. The model
///   holds the pre-write state and would answer without them, so the guard
///   would judge a write against a store missing the facts that make it valid.
///   Suspending here rather than dropping the model is what lets the write
///   MAINTAIN it afterwards instead of forcing a rebuild.
/// - Attachments. `facts_source()` becomes a `UNION ALL` over composed layers
///   and `canonical_id` starts rewriting ids; the model is built from one
///   database and knows neither. Checking attachments covers aliasing too,
///   because `canonical_id` is the identity when there are none.
///
/// Overlay composition and tombstone resolution need no separate check: an
/// overlay is a named graph, so `is_root_default` already excludes it.
///
/// **A `false` here is not a performance bug.** A query that time-travels is
/// slower because it is a different question, not because an optimization is
/// missing.
#[must_use]
pub fn read_model_applicable(store: &Store, ctx: &crate::sparql::TemporalContext) -> bool {
    store.read_model_enabled()
        && !store.write_in_progress()
        && ctx.valid_at.is_none()
        && ctx.as_of_tx.is_none()
        && ctx.named_dataset.is_none()
        // Any SINGLE graph, not just ROOT (quipu-nip): the model answers one
        // graph's own facts — the same scope the SQL path's `g IN (…)` filter
        // reads — so a query scoped to a small derived graph gets the fast
        // path even when ROOT is past the budget. Unions and `GRAPH ?g` keep
        // SQL: a model holds one graph and no per-row g.
        && ctx
            .graph
            .single_graph()
            .is_some_and(|g| store.read_model_affordable(g))
        && !store.has_attachments()
}

impl Store {
    /// Current fact count in a graph — the cheap check that decides whether
    /// building a read model is affordable, without building one to find out.
    ///
    /// # Errors
    /// [`crate::Error::Sqlite`] if the count fails.
    pub fn current_fact_count(&self, graph: i64) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM facts WHERE op = 1 AND valid_to IS NULL AND g = ?1",
            rusqlite::params![graph],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    /// How many facts [`Store::facts_as_of_in_graph`] would return for a tx
    /// cut, counted rather than read: `GET /diff`'s affordability check
    /// (aegis-4mk). Same predicate as that read.
    pub fn fact_count_as_of(&self, graph: i64, tx: i64) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM facts WHERE op = 1 AND g = ?1 AND tx <= ?2 \
             AND (retracted_tx IS NULL OR retracted_tx > ?2)",
            rusqlite::params![graph, tx],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    /// Whether a read model for `graph` fits the configured budget.
    ///
    /// Checked with a `COUNT`, not by building one and measuring — on the
    /// stores where the answer is "no", building to find out is precisely the
    /// cost being avoided.
    #[must_use]
    pub fn read_model_affordable(&self, graph: i64) -> bool {
        let models = self.read_model.borrow();
        if models.contains_key(&graph) {
            return true; // already paid for
        }
        // The budget bounds the COMBINED resident size (quipu-nip): a second
        // graph's model is affordable only if it fits alongside what is
        // already held, so per-graph models cannot multiply past the ceiling.
        let resident: usize = models.values().map(ReadModel::len).sum();
        let fits = |n: usize| n.saturating_add(resident) <= self.read_model_max_triples.get();
        // Only a recent "too big" is reused. A stale "fits" could build a model
        // past the budget for a graph that grew meanwhile; a stale "too big"
        // only keeps the SQL path, which answers the same rows. A graph that
        // fits is counted again, and stops being counted once its model is
        // resident (the early return above).
        if let Some((taken, n)) = self.affordability_counts.borrow().get(&graph)
            && taken.elapsed() < AFFORDABILITY_COUNT_TTL
            && !fits(*n)
        {
            return false;
        }
        // Within one query snapshot the count cannot have changed, so a count
        // already taken decides against the CURRENT resident size and budget.
        if let Some(n) = self
            .query_fact_counts
            .borrow()
            .as_ref()
            .and_then(|counts| counts.get(&graph).copied())
        {
            return fits(n);
        }
        let Ok(n) = self.current_fact_count(graph) else {
            return false;
        };
        if let Some(counts) = self.query_fact_counts.borrow_mut().as_mut() {
            counts.insert(graph, n);
        }
        self.affordability_counts
            .borrow_mut()
            .insert(graph, (crate::time::Stopwatch::start(), n));
        fits(n)
    }

    /// Ceiling on how many triples a resident read model may hold.
    #[must_use]
    pub fn read_model_max_triples(&self) -> usize {
        self.read_model_max_triples.get()
    }

    /// Cap the resident read model's size. Above this, queries use SQL.
    ///
    /// At the measured ~320 bytes/triple, the default of
    /// [`DEFAULT_READ_MODEL_MAX_TRIPLES`] is roughly 320 MB. A store past it
    /// keeps the SQL path — slower on joins, but that is the behaviour it
    /// already had, not a regression. Scoping the model to a distilled graph
    /// rather than the whole episode log is the real answer at that size
    /// (`quipu-nip`).
    pub fn set_read_model_max_triples(&self, max: usize) {
        self.read_model_max_triples.set(max);
    }
}

#[cfg(test)]
#[path = "count_snapshot_tests.rs"]
mod count_snapshot_tests;
