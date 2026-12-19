//! Stream FTS5 rank order and preserve deterministic entity/fact cutoff ties.
use super::super::shared::Winner;

pub(super) fn stream_sql(columns: &str, conditions: &str) -> String {
    format!("SELECT {columns}
            FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid)
            WHERE lexical_fts MATCH ?1 AND rank MATCH 'bm25(16.0,1.0,1.0,8.0,8.0,1.0)' AND {conditions}
            ORDER BY lexical_fts.rank")
}

pub(super) fn sort<T>(hits: &mut [Winner<T>]) {
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.entity_id.cmp(&b.entity_id))
            .then_with(|| a.graph_id.cmp(&b.graph_id))
            .then_with(|| a.rowid.abs().cmp(&b.rowid.abs()))
    });
}

#[cfg(test)]
#[path = "search_order/tests.rs"]
mod tests;
