//! Rank first, render evidence for winners only.
//!
//! The ranked FTS5 cursor projects only what ranking, deduplication and tie
//! resolution read: entity, score, fact row and the signed FTS row id. Text,
//! highlights, snippet and literal metadata are evaluated afterwards for the
//! retained winners alone, by exact signed FTS row id and the same MATCH
//! expression, inside the snapshot that produced the ranking.
use super::super::LexicalMatch;
use crate::vector::VectorMatch;
use crate::{Error, Result};
use rusqlite::{Connection, params};

/// Weights shared by the rank projection, `rank MATCH` and the legacy order.
pub(super) const BM25: &str = "bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0)";

/// Ranking projection: entity, score, fact row, signed FTS row id.
pub(super) const RANK_COLUMNS: &str =
    "f.e, -bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.rowid, lexical_fts.rowid";

/// Evidence projection, evaluated only for winners.
const EVIDENCE_COLUMNS: &str = "f.e, f.rowid, CASE WHEN lexical_fts.rowid<0 THEN description ELSE coalesce(nullif(label,''),nullif(alt_label,''),nullif(description,''),nullif(attributes,''),nullif(type_names,''),iri_tokens) END, f.valid_from, f.valid_to, language, datatype, type_iri, f.g, CASE WHEN highlight(lexical_fts,0,char(30),char(31)) != label THEN 'label,' ELSE '' END || CASE WHEN highlight(lexical_fts,1,char(30),char(31)) != alt_label THEN 'alt_label,' ELSE '' END || CASE WHEN highlight(lexical_fts,2,char(30),char(31)) != description THEN 'description,' ELSE '' END || CASE WHEN highlight(lexical_fts,3,char(30),char(31)) != attributes THEN 'attributes,' ELSE '' END || CASE WHEN highlight(lexical_fts,4,char(30),char(31)) != type_names THEN 'type_names,' ELSE '' END || CASE WHEN highlight(lexical_fts,5,char(30),char(31)) != iri_tokens THEN 'iri_tokens,' ELSE '' END, snippet(lexical_fts,-1,char(30),char(31),'…',32)";

/// Join shared by ranking and evidence: signed FTS row ids address facts.
pub(super) const FROM: &str = "FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid)";

/// A retained candidate: exactly the state ranking and tie resolution read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Winner {
    pub(super) entity_id: i64,
    pub(super) score: f64,
    pub(super) fact_id: i64,
    pub(super) fts_rowid: i64,
}

impl Winner {
    pub(super) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            entity_id: row.get(0)?,
            score: row.get(1)?,
            fact_id: row.get(2)?,
            fts_rowid: row.get(3)?,
        })
    }
}

/// Render evidence for `winners`, in order, from their exact FTS rows.
///
/// The caller holds the read snapshot that ranked them, so a winner that is
/// missing or whose fact changed is an invariant violation, never a fallback.
pub(super) fn render(
    conn: &Connection,
    expr: &str,
    winners: &[Winner],
) -> Result<Vec<LexicalMatch>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {EVIDENCE_COLUMNS} {FROM} WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid=?2"
    ))?;
    let mut out = Vec::with_capacity(winners.len());
    for winner in winners {
        let mut rows = stmt.query(params![expr, winner.fts_rowid])?;
        let r = rows.next()?.ok_or_else(|| {
            Error::InvalidValue(format!(
                "keyword winner FTS row {} vanished inside its snapshot",
                winner.fts_rowid
            ))
        })?;
        let (entity_id, fact_id): (i64, i64) = (r.get(0)?, r.get(1)?);
        if entity_id != winner.entity_id || fact_id != winner.fact_id {
            return Err(Error::InvalidValue(format!(
                "keyword winner FTS row {} changed identity inside its snapshot",
                winner.fts_rowid
            )));
        }
        out.push(LexicalMatch {
            matched: VectorMatch {
                entity_id,
                text: r.get(2)?,
                score: winner.score,
                valid_from: r.get(3)?,
                valid_to: r.get(4)?,
            },
            language: r.get(5)?,
            datatype: r.get(6)?,
            type_iri: r.get(7)?,
            graph_id: r.get(8)?,
            matched_fields: r
                .get::<_, String>(9)?
                .split(',')
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect(),
            snippet: r.get(10)?,
        });
    }
    Ok(out)
}

/// Run `read` inside one read snapshot. A shard reader already holds a
/// transaction; an autocommit connection gets a savepoint that is always
/// released, so the ranking cursor reaching EOF cannot end the snapshot
/// before winners are rendered.
pub(super) fn in_snapshot<T>(conn: &Connection, read: impl FnOnce() -> Result<T>) -> Result<T> {
    if !conn.is_autocommit() {
        return read();
    }
    conn.execute_batch("SAVEPOINT lexical_evidence")?;
    let result = read();
    let released = conn.execute_batch("RELEASE lexical_evidence");
    if released.is_err() && !conn.is_autocommit() {
        // Read-only: discarding is equivalent, and must not leak a transaction.
        let _ = conn.execute_batch("ROLLBACK TO lexical_evidence; RELEASE lexical_evidence");
        if !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
        }
    }
    let value = result?;
    released?;
    Ok(value)
}

#[cfg(test)]
#[path = "search_evidence_tests.rs"]
mod tests;
