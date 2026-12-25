//! SQLite vector schema, including persistent historical coverage.
use rusqlite::{Connection, OptionalExtension};

/// Schema for the vectors table, created alongside the fact log.
pub(crate) const VECTORS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS vectors (
    entity_id  INTEGER NOT NULL,
    text       TEXT    NOT NULL,
    embedding  BLOB    NOT NULL,
    valid_from TEXT    NOT NULL,
    valid_to   TEXT,
    PRIMARY KEY (entity_id, valid_from)
);
CREATE INDEX IF NOT EXISTS idx_vectors_valid ON vectors(valid_to);
-- Current-row probe. The table is temporal, so a frequently re-embedded entity
-- holds many superseded rows; without this index `entity_id = ? AND valid_to IS
-- NULL` walks every version through the primary key and reads each row (its
-- valid_to sits after the embedding BLOB) to find the one current row. With
-- ANALYZE statistics the planner can also choose idx_vectors_valid and scan all
-- current rows per probe. This is the sqlite_metadata phase of a vector search.
CREATE INDEX IF NOT EXISTS idx_vectors_current ON vectors(entity_id, valid_from)
    WHERE valid_to IS NULL;
-- Identities alone cannot detect delete/reinsert or replacement of vector bytes.
-- Keep an invalidation epoch in SQLite so every connection and older writer
-- participates, and rollback restores both the vectors and their epoch.
CREATE TABLE IF NOT EXISTS vector_cache_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    epoch INTEGER NOT NULL CHECK (typeof(epoch) = 'integer'),
    high_water INTEGER NOT NULL
);
INSERT OR IGNORE INTO vector_cache_state
    SELECT 1, 0, coalesce(max(rowid), 0) FROM vectors;
CREATE TRIGGER IF NOT EXISTS vector_cache_insert AFTER INSERT ON vectors BEGIN
    UPDATE vector_cache_state
       SET epoch = epoch + (NEW.rowid <= high_water),
           high_water = max(high_water, NEW.rowid)
     WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS vector_cache_update
AFTER UPDATE OF entity_id, valid_from, embedding ON vectors BEGIN
    UPDATE vector_cache_state SET epoch = epoch + 1 WHERE id = 1;
END;
-- Closed rows are in no copy, so pruning them must not discard every copy. A
-- later insert that reuses a pruned rowid is at or below the high-water mark,
-- which vector_cache_insert detects.
CREATE TRIGGER IF NOT EXISTS vector_cache_delete AFTER DELETE ON vectors
WHEN OLD.valid_to IS NULL BEGIN
    UPDATE vector_cache_state SET epoch = epoch + 1 WHERE id = 1;
END;
-- A conservative boundary of complete historical embedding coverage. The
-- pruning transaction advances it before committing removed rows; changing
-- retention policy later cannot reconstruct deleted embeddings.
CREATE TABLE IF NOT EXISTS vector_retention_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    retained_from_jd REAL NOT NULL
);
"#;

/// Replace the deletion trigger of a store created before closed rows were
/// exempted: there, each retention batch discarded every loaded copy.
/// Older binaries keep whichever trigger exists and stay exact with this one.
pub(crate) fn migrate_cache_trigger(conn: &Connection) -> rusqlite::Result<()> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM main.sqlite_master \
             WHERE type = 'trigger' AND name = 'vector_cache_delete'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if sql.is_none_or(|sql| sql.contains("WHEN OLD.valid_to IS NULL")) {
        return Ok(());
    }
    let transaction = conn.unchecked_transaction()?;
    transaction.execute_batch("DROP TRIGGER main.vector_cache_delete")?;
    transaction.execute_batch(VECTORS_SQL)?;
    transaction.commit()
}
