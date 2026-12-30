//! Optional compact mirror of the current vector rows (`vectors_current`).
//!
//! A current semantic search scans every current embedding. In `vectors` those
//! rows are interleaved with superseded versions and carry the `text` column,
//! so the scan walks `idx_vectors_valid` and seeks into a table about ten times
//! larger than the rows it scores. `vectors_current` holds only
//! `(entity_id, valid_from, embedding)` for rows whose `valid_to IS NULL`, laid
//! out contiguously, so the same scan reads far fewer pages.
//!
//! The mirror is additive and off by default:
//!
//! - `vectors` stays the authoritative table. It is written exactly as before,
//!   and every read other than the current-only single-query scan still uses it.
//! - Installing the mirror creates the table, three triggers on `vectors` and
//!   backfills the current rows in ONE transaction, so it is never observed
//!   partially filled. The triggers keep it in step with every writer (embed,
//!   close, retention pruning, imports, older binaries) because they live in
//!   the database, not in this code.
//! - The read path uses the mirror only when `search.compact_vectors` is on AND
//!   the table and all three triggers exist. Otherwise it reads `vectors`.
//! - An enrolled file refuses every schema change, so the mirror must be there
//!   before enrollment. `quipu pilot set-prepare` installs it in the owner file.
//!   A server that finds an enrolled file without it serves without it.
//! - Rollback is turning the flag off (reads return to `vectors` at once) and,
//!   to reclaim the space and stop the doubled embedding write,
//!   [`Store::drop_compact_vectors`]: it drops the triggers and the table.
//!
//! Schema questions this answers:
//!
//! - **Keys.** Rows are keyed by `(entity_id, valid_from)`, the same natural key
//!   as `vectors`. No rowid is ever stored or referenced, so `VACUUM` renumbering
//!   rowids cannot detach the mirror from its source. Keying by `entity_id`
//!   alone would drop rows: an entity can hold more than one current row.
//! - **Tie order.** The legacy scan breaks equal scores by scan order, which is
//!   the `vectors` rowid order behind `idx_vectors_valid`: an artefact of
//!   insertion history that `VACUUM` may change. The compact path breaks ties by
//!   `entity_id` ascending instead, a pure function of the data. Its ranking is
//!   the legacy ranking with equal-score runs ordered by `entity_id`; scores and
//!   every non-tied position are identical (see the parity tests).
//! - **Write cost.** While installed, every write of a current embedding also
//!   writes its blob to the mirror (about 1.5 KiB per 384-dim vector, plus the
//!   key index). Closing or pruning a row only deletes from the mirror.

use rusqlite::OptionalExtension;

use crate::error::Result;
use crate::store::Store;

/// Triggers that must all exist for the mirror to be trusted.
const TRIGGERS: [&str; 3] = [
    "vectors_current_ai",
    "vectors_current_au",
    "vectors_current_ad",
];

/// Mirror table.
const TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS vectors_current (
    entity_id  INTEGER NOT NULL,
    valid_from TEXT    NOT NULL,
    embedding  BLOB    NOT NULL,
    UNIQUE (entity_id, valid_from)
);
"#;

/// Maintenance triggers on the authoritative table.
const TRIGGERS_SQL: &str = r#"
CREATE TRIGGER IF NOT EXISTS vectors_current_ai AFTER INSERT ON vectors BEGIN
    DELETE FROM vectors_current
     WHERE entity_id = NEW.entity_id AND valid_from = NEW.valid_from;
    INSERT INTO vectors_current (entity_id, valid_from, embedding)
    SELECT NEW.entity_id, NEW.valid_from, NEW.embedding WHERE NEW.valid_to IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS vectors_current_au
AFTER UPDATE OF entity_id, valid_from, embedding, valid_to ON vectors BEGIN
    DELETE FROM vectors_current
     WHERE entity_id = OLD.entity_id AND valid_from = OLD.valid_from;
    INSERT INTO vectors_current (entity_id, valid_from, embedding)
    SELECT NEW.entity_id, NEW.valid_from, NEW.embedding WHERE NEW.valid_to IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS vectors_current_ad AFTER DELETE ON vectors BEGIN
    DELETE FROM vectors_current
     WHERE entity_id = OLD.entity_id AND valid_from = OLD.valid_from;
END;
"#;

/// Rebuild the mirror from the authoritative table, in key order so the scan
/// reads it sequentially.
const BACKFILL_SQL: &str = "DELETE FROM vectors_current; \
     INSERT INTO vectors_current (entity_id, valid_from, embedding) \
     SELECT entity_id, valid_from, embedding FROM vectors \
     WHERE valid_to IS NULL ORDER BY entity_id, valid_from;";

/// Rollback: triggers first, so no write lands between the two drops.
const DROP_SQL: &str = "DROP TRIGGER IF EXISTS vectors_current_ai; \
     DROP TRIGGER IF EXISTS vectors_current_au; \
     DROP TRIGGER IF EXISTS vectors_current_ad; \
     DROP TABLE IF EXISTS vectors_current;";

/// Current-only scan over the mirror. Same columns as the legacy scan.
pub(super) const SCAN_SQL: &str = "SELECT entity_id, embedding FROM vectors_current";

/// The scan over every current row: the mirror's, or the authoritative table's.
pub(super) fn current_sql(compact: bool) -> &'static str {
    if compact {
        SCAN_SQL
    } else {
        "SELECT entity_id, embedding FROM vectors WHERE valid_to IS NULL"
    }
}

/// Ranking order for the compact scan: score descending, ties by `entity_id`.
pub(super) fn rank(scored: &mut [(i64, f64)]) {
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
}

impl Store {
    /// Install the compact current-vector mirror if it is not complete, and
    /// return the number of rows it holds. Idempotent: an installed mirror is
    /// left as is; a partial one (a trigger or the table missing) is rebuilt.
    pub fn ensure_compact_vectors(&self) -> Result<usize> {
        if !self.compact_vectors_installed()? {
            let tx = self.conn.unchecked_transaction()?;
            self.install_compact_vectors()?;
            tx.commit()?;
        }
        let rows: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM vectors_current", [], |r| r.get(0))?;
        Ok(usize::try_from(rows).unwrap_or(0))
    }

    /// Create and fill the mirror inside the caller's transaction, unless it is
    /// already complete.
    pub(crate) fn install_compact_vectors(&self) -> Result<()> {
        if !self.compact_vectors_installed()? {
            self.conn.execute_batch(TABLE_SQL)?;
            self.conn.execute_batch(TRIGGERS_SQL)?;
            self.conn.execute_batch(BACKFILL_SQL)?;
        }
        Ok(())
    }

    /// Remove the compact mirror and its triggers. `vectors` is untouched, so
    /// every search keeps working from it. Safe when nothing is installed.
    pub fn drop_compact_vectors(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(DROP_SQL)?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the mirror table and every maintenance trigger exist.
    pub fn compact_vectors_installed(&self) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2 AND tbl_name = ?3",
        )?;
        let mut present = |kind: &str, name: &str, table: &str| -> Result<bool> {
            Ok(stmt
                .query_row([kind, name, table], |_| Ok(()))
                .optional()?
                .is_some())
        };
        if !present("table", "vectors_current", "vectors_current")? {
            return Ok(false);
        }
        for trigger in TRIGGERS {
            if !present("trigger", trigger, "vectors")? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether a current search should scan the mirror: opted in and complete.
    pub(super) fn compact_vectors_active(&self) -> Result<bool> {
        Ok(self.search_config().compact_vectors && self.compact_vectors_installed()?)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod benchmark;
