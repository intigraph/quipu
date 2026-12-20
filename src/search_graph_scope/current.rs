//! Distinct current subjects, maintained in the same transaction as facts.
use rusqlite::Connection;

use crate::{Result, Store};

pub(crate) fn installed(conn: &Connection) -> Result<bool> {
    // Reject unrelated schema entries before checking object types and
    // trigger ownership on every current membership lookup.
    Ok(conn.query_row(
        "SELECT count(*)=5 FROM main.sqlite_master WHERE name GLOB 'search_*' AND (
         (type='table' AND name='search_graph_members') OR
         (type='index' AND name='search_graph_members_entity') OR
         (type='trigger' AND tbl_name='facts' AND name IN
          ('search_members_insert','search_members_update','search_members_delete')))",
        [],
        |r| r.get(0),
    )?)
}

/// Suspend derived maintenance during an owned-copy rewrite or export.
pub(crate) fn suspend_members(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS main.search_members_insert;
         DROP TRIGGER IF EXISTS main.search_members_update;
         DROP TRIGGER IF EXISTS main.search_members_delete;
         DELETE FROM main.search_graph_members;",
    )?;
    Ok(())
}

/// Writer-only, additive migration. Missing maintenance triggers force a rebuild.
pub(crate) fn initialize_members(conn: &Connection) -> Result<()> {
    if installed(conn)? {
        return Ok(());
    }
    conn.execute_batch("SAVEPOINT search_members_install")?;
    let outcome = conn.execute_batch(
        "DROP TRIGGER IF EXISTS main.search_members_insert;
         DROP TRIGGER IF EXISTS main.search_members_update;
         DROP TRIGGER IF EXISTS main.search_members_delete;
         CREATE TABLE IF NOT EXISTS main.search_graph_members (
             g INTEGER NOT NULL, e INTEGER NOT NULL, PRIMARY KEY(g,e)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS main.search_graph_members_entity ON search_graph_members(e,g);
         DELETE FROM main.search_graph_members;
         INSERT INTO main.search_graph_members SELECT DISTINCT g,e FROM main.facts
             WHERE op=1 AND valid_to IS NULL;
         CREATE TRIGGER main.search_members_insert AFTER INSERT ON facts BEGIN
             INSERT INTO search_graph_members
                 SELECT NEW.g,NEW.e WHERE NEW.op=1 AND NEW.valid_to IS NULL
                   AND NOT EXISTS(SELECT 1 FROM search_graph_members WHERE g=NEW.g AND e=NEW.e);
             DELETE FROM search_graph_members WHERE e=NEW.e
               AND NOT EXISTS(SELECT 1 FROM facts WHERE g=search_graph_members.g
                              AND e=search_graph_members.e AND op=1 AND valid_to IS NULL);
         END;
         CREATE TRIGGER main.search_members_delete AFTER DELETE ON facts
         WHEN OLD.op=1 AND OLD.valid_to IS NULL BEGIN
             DELETE FROM search_graph_members WHERE g=OLD.g AND e=OLD.e
               AND NOT EXISTS(SELECT 1 FROM facts WHERE g=OLD.g AND e=OLD.e
                              AND op=1 AND valid_to IS NULL);
         END;
         CREATE TRIGGER main.search_members_update AFTER UPDATE ON facts BEGIN
             INSERT INTO search_graph_members
                 SELECT NEW.g,NEW.e WHERE NEW.op=1 AND NEW.valid_to IS NULL
                   AND NOT EXISTS(SELECT 1 FROM search_graph_members WHERE g=NEW.g AND e=NEW.e);
             DELETE FROM search_graph_members WHERE e IN (OLD.e,NEW.e)
               AND NOT EXISTS(SELECT 1 FROM facts WHERE g=search_graph_members.g
                              AND e=search_graph_members.e AND op=1 AND valid_to IS NULL);
         END;",
    );
    if let Err(error) = outcome {
        crate::store::release::rollback_release(conn, "search_members_install")?;
        return Err(error.into());
    }
    crate::store::release::release(conn, "search_members_install")?;
    Ok(())
}

impl super::GraphScope {
    pub(super) fn indexed_entities(
        &self,
        store: &Store,
    ) -> Result<Option<std::collections::HashSet<i64>>> {
        if !installed(&store.conn)? {
            return Ok(None);
        }
        let mut out = std::collections::HashSet::new();
        let mut stmt = store
            .conn
            .prepare_cached("SELECT e FROM main.search_graph_members WHERE g=?1")?;
        for graph in &self.ids {
            for entity in stmt.query_map([graph], |r| r.get::<_, i64>(0))? {
                out.insert(entity?);
            }
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
#[path = "current_tests.rs"]
mod tests;
