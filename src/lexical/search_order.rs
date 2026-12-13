//! Stream FTS5 rank order and preserve deterministic entity/fact cutoff ties.
use super::super::LexicalMatch;

pub(super) fn stream_sql(sql: &str) -> String {
    sql.replace(
        "ORDER BY bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.e, f.rowid",
        "ORDER BY lexical_fts.rank",
    )
    .replace(
        "WHERE lexical_fts MATCH ?1 AND",
        "WHERE lexical_fts MATCH ?1 AND rank MATCH 'bm25(16.0,1.0,1.0,8.0,8.0,1.0)' AND",
    )
    .replace(
        "\n            FROM lexical_fts JOIN facts",
        ", f.rowid\n            FROM lexical_fts JOIN facts",
    )
}

pub(super) fn sort(hits: &mut [(i64, LexicalMatch)]) {
    hits.sort_by(|a, b| {
        b.1.matched
            .score
            .total_cmp(&a.1.matched.score)
            .then_with(|| a.1.matched.entity_id.cmp(&b.1.matched.entity_id))
            .then_with(|| a.0.cmp(&b.0))
    });
}

#[cfg(test)]
#[path = "search_order/tests.rs"]
mod tests;
