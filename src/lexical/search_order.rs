//! Stream FTS5 rank order and preserve deterministic entity/fact cutoff ties.
use super::evidence::Winner;

pub(super) fn stream_sql(sql: &str) -> String {
    sql.replace(
        "ORDER BY bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.e, f.rowid",
        "ORDER BY lexical_fts.rank",
    )
    .replace(
        "WHERE lexical_fts MATCH ?1 AND",
        "WHERE lexical_fts MATCH ?1 AND rank MATCH 'bm25(16.0,1.0,1.0,8.0,8.0,1.0)' AND",
    )
}

pub(super) fn sort(hits: &mut [Winner]) {
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.entity_id.cmp(&b.entity_id))
            .then_with(|| a.fact_id.cmp(&b.fact_id))
    });
}

#[cfg(test)]
#[path = "search_order/tests.rs"]
mod tests;
