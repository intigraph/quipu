//! Choose a fact source together with its snapshot visibility conditions.

use super::{
    Bindings, Result, ScanMode, Store, TemporalContext, TriplePattern, temporal_visibility,
};
use crate::sparql::graph_membership;
use rusqlite::types::ToSql;

pub(super) struct Seek<'a> {
    pub(super) store: &'a Store,
    pub(super) ctx: &'a TemporalContext,
    pub(super) tp: &'a TriplePattern,
    pub(super) bindings: &'a Bindings,
    pub(super) substring_candidates: bool,
}

impl<'a> Seek<'a> {
    pub(super) fn source(
        self,
        mode: ScanMode<'_>,
        mut indexed_source: Option<&'a str>,
        conditions: &mut Vec<String>,
        sql_params: &mut Vec<Box<dyn ToSql>>,
    ) -> Result<&'a str> {
        let Self {
            store,
            ctx,
            tp,
            bindings,
            substring_candidates,
        } = self;
        if indexed_source.is_none()
            && !substring_candidates
            && graph_membership::pinned_predicate(store, ctx, tp, bindings)?
        {
            conditions.push("valid_to IS NULL AND g > 0".into());
            indexed_source = Some("facts INDEXED BY idx_current_gaev");
        } else {
            temporal_visibility::add_conditions(ctx, conditions, sql_params);
        }

        // quipu #75: `facts_source()` is the literal `facts` for a store with no
        // attachments, so this is byte-identical to the SQL above for every store
        // that did not ask to compose. With attachments it is a `UNION ALL` over
        // main and each layer's CONTRIBUTED graphs; the conditions above stay
        // outside it and SQLite pushes them into each branch — measured, and
        // asserted by `graph_predicate_is_pushed_into_each_union_branch`.
        //
        // This is the ONLY query-path site that composes. The other readers of
        // `facts` are either the write path, local bookkeeping, or deliberately
        // ROOT-scoped — and an attachment contributes only NAMED graphs, so a
        // ROOT-scoped read could not see one even if it composed.
        // A complete scoped FTS list must drive primary-key lookups. Without
        // this hint SQLite prefers the predicate index and retests every value.
        // The candidate flag proves primary-only facts and retains every filter.
        let facts = if let Some(source) = indexed_source {
            source
        } else if substring_candidates {
            "facts NOT INDEXED"
        } else if matches!(mode, ScanMode::Retained | ScanMode::Streamed) {
            if let Some(source) = graph_membership::object_source(store, ctx, tp, bindings)? {
                source
            } else {
                graph_membership::predicate_source(store, ctx, tp, bindings)?
                    .unwrap_or(store.facts_source())
            }
        } else {
            store.facts_source()
        };
        Ok(facts)
    }
}
