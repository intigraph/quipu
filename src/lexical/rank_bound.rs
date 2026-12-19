//! Bound the number of documents FTS5 scores for one keyword request.
//!
//! `ORDER BY rank` makes FTS5 compute BM25 for EVERY matching document before
//! it yields the first row, and BM25 reads each document's size record. A
//! broad one-word query therefore costs time proportional to its document
//! frequency, not to the requested limit. When the expression matches more
//! than `keyword_rank_max_documents` indexed documents, ranking falls back to
//! the title and type columns; if those also exceed the bound, nothing is
//! ranked. Either way the caller receives an explicit [`KeywordBound`], which
//! the search response reports as truncated and incomplete.
use rusqlite::Connection;

use crate::Result;

/// Title-tier columns: labels and type names, both weighted 8 in BM25.
const TITLE_COLUMNS: &str = "{label type_names}";

/// Why a keyword request ranked fewer documents than its expression matched.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeywordBound {
    /// Configured ceiling on documents ranked per request.
    pub max_ranked_documents: usize,
    /// `"title"` when ranking used only labels and type names, `"none"` when
    /// even that tier exceeded the ceiling and no document was ranked.
    pub ranked_fields: &'static str,
    /// Documents the ranked expression matched (at most the ceiling).
    pub ranked_documents: usize,
}

/// Count matches for `expr`, stopping one past `max` so the count itself
/// stays bounded.
pub(crate) fn bounded_count(conn: &Connection, expr: &str, max: usize) -> Result<usize> {
    let cap = i64::try_from(max.saturating_add(1)).unwrap_or(i64::MAX);
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM lexical_fts WHERE lexical_fts MATCH ?1 LIMIT ?2)",
        rusqlite::params![expr, cap],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// Restrict an expression to the title tier. FTS5 intersects nested column
/// filters, so a field-selected expression keeps its own restriction.
pub(crate) fn title_expression(expr: &str) -> String {
    format!("{TITLE_COLUMNS} : ({expr})")
}

/// Choose the expression to rank. `max == 0` disables the bound. Returns the
/// expression (or `None` when nothing may be ranked) and the bound, if any.
pub(crate) fn select(
    conn: &Connection,
    expr: String,
    max: usize,
) -> Result<(Option<String>, Option<KeywordBound>)> {
    if max == 0 || bounded_count(conn, &expr, max)? <= max {
        return Ok((Some(expr), None));
    }
    let title = title_expression(&expr);
    let ranked = bounded_count(conn, &title, max)?;
    if ranked <= max {
        let bound = KeywordBound {
            max_ranked_documents: max,
            ranked_fields: "title",
            ranked_documents: ranked,
        };
        return Ok((Some(title), Some(bound)));
    }
    let bound = KeywordBound {
        max_ranked_documents: max,
        ranked_fields: "none",
        ranked_documents: 0,
    };
    Ok((None, Some(bound)))
}

#[cfg(test)]
#[path = "rank_bound_tests.rs"]
mod tests;
