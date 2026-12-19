//! Current entity documents complement the immutable assertion index. Historical
//! queries continue to use assertion text; current documents share the vector
//! text builder and are explicitly rebuilt by bounded maintenance. Negative
//! FTS rowids reserve one entity document per representative positive fact
//! rowid, in the SAME corpus so BM25 statistics remain comparable. The small
//! keyed mapping makes invalidation independent of a subject's reference fanout.
use super::*;

pub(super) fn initialize(s: &Store) -> Result<()> {
    s.conn.execute_batch("SAVEPOINT entity_lexical_setup")?;
    let outcome = s.conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS entity_lexical_documents (entity_id INTEGER NOT NULL, graph_id INTEGER NOT NULL, fact_id INTEGER NOT NULL, PRIMARY KEY(entity_id,graph_id));
        CREATE TRIGGER IF NOT EXISTS entity_lexical_insert AFTER INSERT ON facts BEGIN
            DELETE FROM lexical_fts WHERE rowid IN
                (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=NEW.e AND graph_id=NEW.g);
            DELETE FROM entity_lexical_documents WHERE entity_id=NEW.e AND graph_id=NEW.g;
        END;
        CREATE TRIGGER IF NOT EXISTS entity_lexical_delete BEFORE DELETE ON facts BEGIN
            DELETE FROM lexical_fts WHERE rowid IN
                (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=OLD.e AND graph_id=OLD.g);
            DELETE FROM entity_lexical_documents WHERE entity_id=OLD.e AND graph_id=OLD.g;
        END;
        CREATE TRIGGER IF NOT EXISTS entity_lexical_update BEFORE UPDATE ON facts BEGIN
            DELETE FROM lexical_fts WHERE rowid IN
                (SELECT -fact_id FROM entity_lexical_documents WHERE (entity_id=OLD.e AND graph_id=OLD.g) OR (entity_id=NEW.e AND graph_id=NEW.g));
            DELETE FROM entity_lexical_documents WHERE (entity_id=OLD.e AND graph_id=OLD.g) OR (entity_id=NEW.e AND graph_id=NEW.g);
        END;",
    );
    if outcome.is_err() {
        crate::store::release::rollback_release(&s.conn, "entity_lexical_setup")?;
    } else {
        crate::store::release::release(&s.conn, "entity_lexical_setup")?;
    }
    Ok(outcome?)
}

pub(super) fn drop_index(s: &Store) -> Result<()> {
    if !s.entity_lexical_ready()? {
        return Ok(());
    }
    s.conn.execute_batch("DROP TRIGGER IF EXISTS entity_lexical_insert; DROP TRIGGER IF EXISTS entity_lexical_delete; DROP TRIGGER IF EXISTS entity_lexical_update; DELETE FROM lexical_fts WHERE rowid<0; DROP TABLE IF EXISTS entity_lexical_documents;")?;
    Ok(())
}

impl Store {
    /// Rebuild current keyword documents in each graph containing this entity.
    /// Dry runs count changed documents without schema or data writes. An
    /// uninitialized keyword index stays uninitialized and returns zero.
    pub fn refresh_entity_lexical(&self, entity: i64, dry_run: bool) -> Result<usize> {
        if !self.entity_lexical_ready()? {
            return Ok(0);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT g FROM facts WHERE e=?1 AND op=1 AND valid_to IS NULL")?;
        let graphs = stmt
            .query_map([entity], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut changed = 0;
        for graph in graphs {
            changed += usize::from(self.refresh_entity_lexical_in_graph(entity, graph, dry_run)?);
        }
        Ok(changed)
    }

    pub(crate) fn entity_lexical_ready(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='entity_lexical_documents')",
            [],
            |r| r.get(0),
        )?)
    }

    /// Refresh the current keyword documents of every entity a committed
    /// write touched, under ONE savepoint. Outside a transaction each
    /// per-entity savepoint was its own durable commit (a WAL sync) and its
    /// own FTS5 segment, so an episode paid one commit per touched node and
    /// fed the segment merger in proportion. A failure rolls back the whole
    /// batch; the insertion triggers have already cleared each touched
    /// document, so the store is left exactly as an unrefreshed write leaves it.
    pub(crate) fn refresh_entities_lexical_in_graph(
        &self,
        entities: &[i64],
        graph: i64,
    ) -> Result<()> {
        if entities.is_empty() {
            return Ok(());
        }
        self.conn.execute_batch("SAVEPOINT entity_lexical_batch")?;
        let outcome = entities.iter().try_for_each(|&entity| {
            self.refresh_entity_lexical_in_graph(entity, graph, false)
                .map(drop)
        });
        if outcome.is_err() {
            crate::store::release::rollback_release(&self.conn, "entity_lexical_batch")?;
        } else {
            crate::store::release::release(&self.conn, "entity_lexical_batch")?;
        }
        outcome
    }

    pub(crate) fn refresh_entity_lexical_in_graph(
        &self,
        entity: i64,
        graph: i64,
        dry_run: bool,
    ) -> Result<bool> {
        let crate::embedding::EntityDocument {
            text,
            label,
            types,
            locations,
        } = crate::embedding::build_entity_document_in_graph(self, entity, graph)?;
        let row: Option<i64> = self
            .conn
            .query_row(
                "SELECT rowid FROM facts WHERE e=?1 AND g=?2 AND op=1 AND valid_to IS NULL LIMIT 1",
                params![entity, graph],
                |r| r.get(0),
            )
            .optional()?;
        let Some(row) = row else { return Ok(false) };
        let stored: Option<String> = self
            .conn
            .query_row(
                "SELECT description FROM lexical_fts WHERE rowid=?1",
                [-row],
                |r| r.get(0),
            )
            .optional()?;
        if stored.as_deref() == Some(text.as_str()) || (stored.is_none() && text.is_empty()) {
            return Ok(false);
        }
        if !dry_run {
            self.conn
                .execute_batch("SAVEPOINT entity_lexical_refresh")?;
            let outcome = (|| -> Result<()> {
                self.conn.execute("DELETE FROM lexical_fts WHERE rowid IN (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=?1 AND graph_id=?2)", params![entity,graph])?;
                self.conn.execute(
                    "DELETE FROM entity_lexical_documents WHERE entity_id=?1 AND graph_id=?2",
                    params![entity, graph],
                )?;
                if !text.is_empty() {
                    self.conn.execute("INSERT INTO entity_lexical_documents(entity_id,graph_id,fact_id) VALUES(?1,?2,?3)", params![entity,graph,row])?;
                    self.conn.execute(
                        "INSERT INTO lexical_fts(rowid,description,graph_id,label,type_names,attributes) VALUES(?1,?2,?3,?4,?5,?6)",
                        params![-row, text, graph, label, types, locations],
                    )?;
                }
                Ok(())
            })();
            if outcome.is_err() {
                crate::store::release::rollback_release(&self.conn, "entity_lexical_refresh")?;
            } else {
                crate::store::release::release(&self.conn, "entity_lexical_refresh")?;
            }
            outcome?;
        }
        Ok(true)
    }
}
