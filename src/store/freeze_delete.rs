//! Deep-freeze row removal: delete a frozen graph's local `facts` rows with
//! set-based upkeep of what the `facts` DELETE triggers maintain.
//!
//! Split from [`super::freeze`] for the file-size ratchet. A plain
//! `DELETE ... WHERE g = ?` fires every DELETE trigger once per row — the
//! lexical and substring FTS deletes, the entity-document cleanup, a full
//! projection recompute per projected attribute, and two guards. On a
//! multi-million-row graph that per-row work, not the B-tree deletes, is the
//! cost. When every DELETE trigger on `facts` is one recognised here, the same
//! end state is reached with one statement per trigger instead:
//!
//! - **Guards** (fluent immutable records, routed-graph fence) are checked once
//!   for the whole graph and refuse with the trigger's own message.
//! - **Derived rows** (FTS documents, entity documents, substring facts,
//!   projection rows) are deleted by set, keyed exactly as each trigger keys
//!   them.
//! - The triggers are dropped for the row delete and recreated from their own
//!   captured SQL, in their original order, inside the caller's savepoint — so
//!   the committed schema is unchanged and a failure anywhere undoes it all.
//!
//! Recognition is by exact (whitespace-normalised) trigger text, and for
//! projections by the generated shape. **Any DELETE trigger not recognised —
//! or any TEMP trigger on `facts` — falls back to the plain per-row delete**,
//! so a trigger added or changed elsewhere makes freeze slower, never wrong.
//! `the_bulk_path_is_taken_for_every_shipped_delete_trigger` fails when a
//! shipped trigger drifts out of recognition.

use rusqlite::{Connection, params};

use super::projections::version_upsert;
use crate::error::{Error, Result};

/// Fact rowids of the graph, as a reusable subquery over `?1 = g`.
const GRAPH_ROWIDS: &str = "SELECT rowid FROM main.facts WHERE g = ?1";

const SUBSTRING_DELETE: &str = "CREATE TRIGGER substring_delete AFTER DELETE ON facts BEGIN \
     DELETE FROM substring_fts WHERE rowid=OLD.rowid; \
     DELETE FROM substring_facts WHERE fact_id=OLD.rowid; END";

const LEXICAL_DELETE: &str = "CREATE TRIGGER lexical_delete AFTER DELETE ON facts BEGIN \
     UPDATE lexical_progress SET documents=documents-1 WHERE id=1 \
     AND EXISTS(SELECT 1 FROM lexical_fts WHERE rowid=OLD.rowid); \
     DELETE FROM lexical_fts WHERE rowid=OLD.rowid; END";

const ENTITY_LEXICAL_DELETE: &str = "CREATE TRIGGER entity_lexical_delete BEFORE DELETE ON facts \
     BEGIN DELETE FROM lexical_fts WHERE rowid IN \
     (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=OLD.e AND graph_id=OLD.g); \
     DELETE FROM entity_lexical_documents WHERE entity_id=OLD.e AND graph_id=OLD.g; END";

const SEARCH_MEMBERS_DELETE: &str = "CREATE TRIGGER search_members_delete AFTER DELETE ON facts
    WHEN OLD.op=1 AND OLD.valid_to IS NULL BEGIN
    DELETE FROM search_graph_members WHERE g=OLD.g AND e=OLD.e
    AND NOT EXISTS(SELECT 1 FROM facts WHERE g=OLD.g AND e=OLD.e
    AND op=1 AND valid_to IS NULL); END";

const FLUENT_MESSAGE: &str = "fluent immutable record cannot be deleted";

/// What one recognised DELETE trigger maintains, as set-based work.
enum Upkeep {
    Substring,
    Lexical,
    EntityLexical,
    SearchMembers,
    Fluent,
    Fence,
    /// A projection table and the attribute ids its trigger fires on.
    Projection {
        table: String,
        ids: String,
        bump: Option<String>,
    },
}

fn normalise(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Classify one DELETE trigger, or `None` when it is not one we can replace.
fn recognise(name: &str, sql: &str) -> Option<Upkeep> {
    let sql = normalise(sql);
    let known = [
        (SUBSTRING_DELETE, Upkeep::Substring),
        (LEXICAL_DELETE, Upkeep::Lexical),
        (ENTITY_LEXICAL_DELETE, Upkeep::EntityLexical),
        (SEARCH_MEMBERS_DELETE, Upkeep::SearchMembers),
    ];
    for (text, upkeep) in known {
        if sql == normalise(text) {
            return Some(upkeep);
        }
    }
    if sql == normalise(&fluent_delete_sql()) {
        return Some(Upkeep::Fluent);
    }
    if sql
        == normalise(&super::routed_fence::stored_trigger_sql(
            "facts", "g", "delete",
        ))
    {
        return Some(Upkeep::Fence);
    }
    recognise_projection(name, &sql)
}

fn fluent_delete_sql() -> String {
    format!(
        "CREATE TRIGGER fluent_fact_delete BEFORE DELETE ON facts WHEN (EXISTS (SELECT 1 FROM \
         facts AS prior JOIN fluent_type_codes AS kind ON prior.v=kind.value WHERE \
         prior.e=OLD.e AND prior.a=(SELECT id FROM terms WHERE iri='{}'))) BEGIN SELECT \
         RAISE(ABORT,'{FLUENT_MESSAGE}'); END",
        crate::namespace::RDF_TYPE
    )
}

/// A projection's `{t}_del` trigger, as `projections` generates it: delete the
/// `(g, e)` row, then re-insert a recompute that reads only facts of that same
/// `(g, e)` with an attribute the trigger fires on, and only when a current
/// key fact exists. Once every row of `g` is gone the last firing for each
/// `(g, e)` finds no such fact, so the end state is "row deleted" for every
/// entity that had a fact of `g` carrying one of `ids`.
fn recognise_projection(name: &str, sql: &str) -> Option<Upkeep> {
    let table = name.strip_suffix("_del")?;
    let projection = table.strip_prefix("qp_proj_")?;
    if !projection
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let head = format!("CREATE TRIGGER {name} AFTER DELETE ON facts WHEN OLD.a IN (");
    let rest = sql.strip_prefix(&head)?;
    let (ids, body) = rest.split_once(") BEGIN ")?;
    let attrs: Vec<i64> = ids
        .split(',')
        .map(|id| id.trim().parse().ok())
        .collect::<Option<_>>()?;
    let body = body.strip_suffix(" END")?;
    let (body, bump) = match body.strip_suffix(&version_upsert(projection, "OLD.g")) {
        Some(body) => (body, Some(version_upsert(projection, "?1"))),
        None => (body, None),
    };
    let body = body
        .strip_prefix(&format!(
            "DELETE FROM {table} WHERE g = OLD.g AND e = OLD.e; INSERT INTO {table} SELECT * FROM \
             (SELECT OLD.g AS g, OLD.e AS e, "
        ))?
        .strip_suffix(") WHERE key IS NOT NULL;")?;
    // Every read of facts is scoped to this (g, e) and to one of the ids.
    let mut reads = body.split("FROM facts WHERE ").skip(1).peekable();
    reads.peek()?;
    for read in reads {
        let a = read.strip_prefix("g = OLD.g AND e = OLD.e AND a = ")?;
        let digits: String = a.chars().take_while(char::is_ascii_digit).collect();
        if !attrs.contains(&digits.parse().ok()?) {
            return None;
        }
    }
    let ids = attrs
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Some(Upkeep::Projection {
        table: table.to_string(),
        ids,
        bump,
    })
}

/// Delete the frozen graph's local rows. A production-size graph is millions
/// of rows across every `facts` index, so the main page cache is raised for
/// exactly this step and restored afterwards: measured on a 57.6 GB store, a
/// 4 GiB cache made the row delete about a fifth faster than 1 GiB and its
/// WAL (and so the checkpoint after it) about a quarter smaller.
pub(crate) fn delete_frozen_rows(conn: &Connection, g: i64) -> Result<usize> {
    let cache: i64 = conn.query_row("PRAGMA main.cache_size", [], |r| r.get(0))?;
    conn.execute_batch(&format!("PRAGMA main.cache_size = -{}", bulk_cache_kib()))?;
    let removed = delete_graph_rows(conn, g);
    conn.execute_batch(&format!("PRAGMA main.cache_size = {cache}"))?;
    removed
}

/// The page-cache cap in KiB for freeze's bulk steps (the archive index
/// build and this delete): a quarter of available memory, within
/// [256 MiB, 4 GiB]; 1 GiB where available memory cannot be read. A cap, not
/// an allocation — pages are only taken as the delete touches them.
pub(crate) fn bulk_cache_kib() -> i64 {
    const MIN: i64 = 256 * 1024;
    const MAX: i64 = 4 * 1024 * 1024;
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|info| {
            info.lines().find_map(|line| {
                line.strip_prefix("MemAvailable:")?
                    .trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse::<i64>()
                    .ok()
            })
        })
        .map_or(1024 * 1024, |kib| (kib / 4).clamp(MIN, MAX))
}

/// Delete every `main.facts` row of graph `g`, returning how many.
///
/// Must run inside the caller's savepoint: it drops and recreates triggers.
pub(crate) fn delete_graph_rows(conn: &Connection, g: i64) -> Result<usize> {
    let triggers: Vec<(String, String)> = conn
        .prepare(
            "SELECT name, sql FROM main.sqlite_master \
             WHERE type = 'trigger' AND tbl_name = 'facts' ORDER BY rowid",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let temp_triggers: i64 = conn.query_row(
        "SELECT count(*) FROM temp.sqlite_master WHERE type = 'trigger' AND tbl_name = 'facts'",
        [],
        |r| r.get(0),
    )?;
    let mut plan = Vec::new();
    for (name, sql) in triggers {
        let words = normalise(&sql);
        if !words.contains(" DELETE ON facts ") && !words.contains(" DELETE ON \"facts\" ") {
            continue;
        }
        match recognise(&name, &sql) {
            Some(upkeep) => plan.push((name, sql, upkeep)),
            None => return plain_delete(conn, g),
        }
    }
    if temp_triggers > 0 {
        return plain_delete(conn, g);
    }

    for (_, _, upkeep) in &plan {
        apply(conn, g, upkeep)?;
    }
    for (name, _, _) in &plan {
        conn.execute_batch(&format!(
            "DROP TRIGGER main.\"{}\"",
            name.replace('"', "\"\"")
        ))?;
    }
    let removed = plain_delete(conn, g)?;
    for (_, sql, _) in &plan {
        conn.execute_batch(sql)?;
    }
    Ok(removed)
}

fn plain_delete(conn: &Connection, g: i64) -> Result<usize> {
    Ok(conn.execute("DELETE FROM main.facts WHERE g = ?1", params![g])?)
}

/// The whole-graph equivalent of one trigger's per-row work.
fn apply(conn: &Connection, g: i64, upkeep: &Upkeep) -> Result<()> {
    match upkeep {
        Upkeep::Fluent => {
            // The per-row guard fires on the first deleted row of any entity
            // that carries a fluent type anywhere, since that type fact still
            // exists at that moment.
            let hit = conn
                .prepare(&format!(
                    "SELECT 1 FROM facts AS prior JOIN fluent_type_codes AS kind \
                     ON prior.v = kind.value \
                     WHERE prior.a = (SELECT id FROM terms WHERE iri = '{}') \
                     AND EXISTS (SELECT 1 FROM main.facts f WHERE f.g = ?1 AND f.e = prior.e) \
                     LIMIT 1",
                    crate::namespace::RDF_TYPE
                ))?
                .exists(params![g])?;
            if hit {
                return Err(Error::Store(FLUENT_MESSAGE.into()));
            }
        }
        Upkeep::Fence => {
            let fenced = conn
                .prepare(&format!(
                    "SELECT 1 FROM main.facts WHERE g = ?1 AND ?1 IN \
                     (SELECT t.id FROM terms t JOIN {} f ON t.iri = f.iri) LIMIT 1",
                    super::routed_fence::FENCE_TABLE
                ))?
                .exists(params![g])?;
            if fenced {
                return Err(Error::PolicyDenied(super::routed_fence::MESSAGE.into()));
            }
        }
        Upkeep::SearchMembers => {
            conn.execute(
                "DELETE FROM main.search_graph_members WHERE g = ?1 AND e IN
                 (SELECT e FROM main.facts WHERE g = ?1 AND op=1 AND valid_to IS NULL)",
                params![g],
            )?;
        }
        Upkeep::EntityLexical => {
            let entities = "SELECT e FROM main.facts WHERE g = ?1";
            conn.execute(
                &format!(
                    "DELETE FROM lexical_fts WHERE rowid IN (SELECT -fact_id FROM \
                     entity_lexical_documents WHERE graph_id = ?1 AND entity_id IN ({entities}))"
                ),
                params![g],
            )?;
            conn.execute(
                &format!(
                    "DELETE FROM entity_lexical_documents \
                     WHERE graph_id = ?1 AND entity_id IN ({entities})"
                ),
                params![g],
            )?;
        }
        Upkeep::Lexical => {
            // The per-row trigger decrements the counter once per fact row
            // that had a document; the delete's change count is that number.
            // Entity documents live at negative rowids and fact documents at
            // the fact's own positive rowid, so the entity cleanup above does
            // not disturb it, exactly as in the per-row order.
            let documents = conn.execute(
                &format!("DELETE FROM lexical_fts WHERE rowid IN ({GRAPH_ROWIDS})"),
                params![g],
            )?;
            conn.execute(
                "UPDATE lexical_progress SET documents = documents - ?1 WHERE id = 1",
                params![i64::try_from(documents).unwrap_or(i64::MAX)],
            )?;
        }
        Upkeep::Substring => {
            conn.execute(
                &format!("DELETE FROM substring_fts WHERE rowid IN ({GRAPH_ROWIDS})"),
                params![g],
            )?;
            conn.execute(
                &format!("DELETE FROM substring_facts WHERE fact_id IN ({GRAPH_ROWIDS})"),
                params![g],
            )?;
        }
        Upkeep::Projection { table, ids, bump } => {
            // One invalidation covers the entire graph, even if no projected
            // key survives or only historical facts match.
            if let Some(sql) = bump {
                conn.execute(sql, params![g])?;
            }
            conn.execute(
                &format!(
                    "DELETE FROM \"{table}\" WHERE g = ?1 AND e IN \
                     (SELECT e FROM main.facts WHERE g = ?1 AND a IN ({ids}))"
                ),
                params![g],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "freeze_delete_tests.rs"]
mod tests;
