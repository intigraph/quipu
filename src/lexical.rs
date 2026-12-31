//! Opt-in, derived FTS5 index of assertions with explicit graph scope. Fact rowids are document ids;
//! triggers maintain it in the fact writer's transaction, including rollback.
//! Valid-time metadata is read from facts, so closing a fact does not rewrite
//! its text or destroy historical search. No search performs a backfill.

use rusqlite::{Connection, OptionalExtension, functions::FunctionFlags, params};

use crate::{Error, Result, Store, Value, vector::VectorMatch};

const COLUMNS: &str = "label, alt_label, description, attributes, type_names, iri_tokens, entity_iri, type_iri, language, datatype, graph_id";
// The source view is accessed by fact rowid (one trigger row or a bounded
// backfill range). NOT INDEXED preserves INTEGER PRIMARY KEY lookup: otherwise
// SQLite can choose the graph index and scan all ROOT facts for every batch.
const SCHEMA: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS lexical_fts USING fts5(
    label, alt_label, description, attributes, type_names, iri_tokens,
    entity_iri UNINDEXED, type_iri UNINDEXED, language UNINDEXED,
    datatype UNINDEXED, graph_id UNINDEXED,
    tokenize = 'unicode61'
);
CREATE TABLE IF NOT EXISTS lexical_progress (
    id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL,
    highwater INTEGER NOT NULL, complete INTEGER NOT NULL,
    documents INTEGER NOT NULL DEFAULT 0 CHECK(documents>=0),
    scope_version INTEGER NOT NULL DEFAULT 2
);
INSERT OR IGNORE INTO lexical_progress(id,cursor,highwater,complete,documents)
    SELECT 1, 0, highwater, highwater=0, 0
    FROM (SELECT coalesce(max(rowid),0) AS highwater FROM facts);
CREATE VIEW IF NOT EXISTS lexical_source AS
SELECT f.rowid AS fact_id,
    CASE WHEN p.iri IN ('http://www.w3.org/2000/01/rdf-schema#label',
                       'http://www.w3.org/2004/02/skos/core#prefLabel')
         THEN quipu_lexical_text(f.v) ELSE '' END AS label,
    CASE WHEN p.iri='http://www.w3.org/2004/02/skos/core#altLabel'
         THEN quipu_lexical_text(f.v) ELSE '' END AS alt_label,
    CASE WHEN p.iri IN ('http://www.w3.org/2000/01/rdf-schema#comment',
                       'http://www.w3.org/2004/02/skos/core#definition')
         THEN quipu_lexical_text(f.v) ELSE '' END AS description,
    CASE WHEN p.iri NOT IN ('http://www.w3.org/2000/01/rdf-schema#label',
              'http://www.w3.org/2004/02/skos/core#prefLabel',
              'http://www.w3.org/2004/02/skos/core#altLabel',
              'http://www.w3.org/2000/01/rdf-schema#comment',
              'http://www.w3.org/2004/02/skos/core#definition')
         THEN quipu_lexical_text(f.v) ELSE '' END AS attributes,
    CASE WHEN p.iri='http://www.w3.org/1999/02/22-rdf-syntax-ns#type'
         THEN quipu_lexical_local(coalesce(o.iri,'')) ELSE '' END AS type_names,
    quipu_lexical_local(e.iri) AS iri_tokens,
    e.iri AS entity_iri,
    CASE WHEN p.iri='http://www.w3.org/1999/02/22-rdf-syntax-ns#type'
         THEN o.iri ELSE NULL END AS type_iri,
    quipu_lexical_language(f.v) AS language,
    quipu_lexical_datatype(f.v) AS datatype,
    f.g AS graph_id
FROM facts f NOT INDEXED JOIN terms e ON e.id=f.e JOIN terms p ON p.id=f.a
LEFT JOIN terms o ON o.id=quipu_lexical_ref(f.v)
WHERE f.op=1;
CREATE TRIGGER IF NOT EXISTS lexical_insert AFTER INSERT ON facts BEGIN
    UPDATE lexical_progress SET documents=documents+1 WHERE id=1
        AND NEW.op=1 AND NOT EXISTS(SELECT 1 FROM lexical_fts WHERE rowid=NEW.rowid);
    INSERT OR REPLACE INTO lexical_fts(rowid,label,alt_label,description,attributes,type_names,iri_tokens,entity_iri,type_iri,language,datatype,graph_id)
    SELECT fact_id,label,alt_label,description,attributes,type_names,iri_tokens,entity_iri,type_iri,language,datatype,graph_id
    FROM lexical_source WHERE fact_id=NEW.rowid;
END;
CREATE TRIGGER IF NOT EXISTS lexical_delete AFTER DELETE ON facts BEGIN
    UPDATE lexical_progress SET documents=documents-1 WHERE id=1
        AND EXISTS(SELECT 1 FROM lexical_fts WHERE rowid=OLD.rowid);
    DELETE FROM lexical_fts WHERE rowid=OLD.rowid;
END;
CREATE TRIGGER IF NOT EXISTS lexical_update AFTER UPDATE OF e,a,v,g,op ON facts BEGIN
    UPDATE lexical_progress SET documents=documents-1 WHERE id=1
        AND EXISTS(SELECT 1 FROM lexical_fts WHERE rowid=OLD.rowid);
    DELETE FROM lexical_fts WHERE rowid=OLD.rowid;
    UPDATE lexical_progress SET documents=documents+1 WHERE id=1 AND NEW.op=1;
    INSERT OR REPLACE INTO lexical_fts(rowid,label,alt_label,description,attributes,type_names,iri_tokens,entity_iri,type_iri,language,datatype,graph_id)
    SELECT fact_id,label,alt_label,description,attributes,type_names,iri_tokens,entity_iri,type_iri,language,datatype,graph_id
    FROM lexical_source WHERE fact_id=NEW.rowid;
END;
"#;

/// Register on every Store connection, including default-off writers reopening
/// an already-indexed database. A trigger must never depend on one caller's
/// decoder installation. Functions are deterministic and have no side effects.
pub(crate) fn register(conn: &Connection) -> rusqlite::Result<()> {
    crate::substring::register(conn)?;
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("quipu_term_key", 1, flags, |ctx| {
        let bytes: Vec<u8> = ctx.get(0)?;
        let value = Value::from_bytes(&bytes)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(value.term_key())
    })?;
    conn.create_scalar_function("quipu_lexical_language", 1, flags, |ctx| {
        let bytes: Vec<u8> = ctx.get(0)?;
        let value = Value::from_bytes(&bytes)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(value.language().map(str::to_owned))
    })?;
    conn.create_scalar_function("quipu_lexical_datatype", 1, flags, |ctx| {
        let bytes: Vec<u8> = ctx.get(0)?;
        let value = Value::from_bytes(&bytes)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(value.datatype().map(str::to_owned))
    })?;
    conn.create_scalar_function("quipu_lexical_text", 1, flags, |ctx| {
        let bytes: Vec<u8> = ctx.get(0)?;
        let value = Value::from_bytes(&bytes)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(match value {
            Value::Str(s) | Value::Lang { lexical: s, .. } | Value::Typed { lexical: s, .. } => s,
            Value::Int(n) => n.to_string(),
            Value::Float(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Ref(_) | Value::Bytes(_) | Value::Triple(_) => String::new(),
        })
    })?;
    conn.create_scalar_function("quipu_lexical_ref", 1, flags, |ctx| {
        let bytes: Vec<u8> = ctx.get(0)?;
        let value = Value::from_bytes(&bytes)
            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
        Ok(if let Value::Ref(id) = value {
            Some(id)
        } else {
            None
        })
    })?;
    conn.create_scalar_function("quipu_lexical_local", 1, flags, |ctx| {
        let iri: String = ctx.get(0)?;
        Ok(local_tokens(&iri))
    })
}

pub(crate) fn local_tokens(iri: &str) -> String {
    let local = iri.rsplit(['/', '#', ':']).next().unwrap_or(iri);
    // Keep the original spelling and add CamelCase word boundaries. FTS5's
    // unicode tokenizer supplies punctuation/hyphen/underscore boundaries.
    let mut words = String::new();
    let mut previous_lower = false;
    for c in local.chars() {
        if previous_lower && c.is_uppercase() {
            words.push(' ');
        }
        words.push(c);
        previous_lower = c.is_lowercase();
    }
    format!("{local} {words}")
}

/// Literal terms and double-quoted phrases, never caller-supplied FTS syntax.
/// Fielded/boolean expressions belong to the later structured-query stage.
pub(crate) fn match_expression(query: &str) -> Result<String> {
    if query.len() > 16_384 {
        return Err(Error::InvalidValue(
            "keyword query exceeds 16384 bytes".into(),
        ));
    }
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    for c in query.chars() {
        if c == '"' {
            if !part.trim().is_empty() {
                parts.push(std::mem::take(&mut part));
            }
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            if !part.is_empty() {
                parts.push(std::mem::take(&mut part));
            }
        } else {
            part.push(c);
        }
    }
    if quoted {
        return Err(Error::InvalidValue("unclosed keyword phrase".into()));
    }
    if !part.trim().is_empty() {
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(Error::InvalidValue("keyword query is empty".into()));
    }
    Ok(parts
        .into_iter()
        .map(|p| format!("\"{}\"", p.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND "))
}

#[derive(Debug, serde::Serialize)]
pub struct LexicalProgress {
    pub cursor: i64,
    pub highwater: i64,
    pub complete: bool,
    pub documents: i64,
}

/// Metadata of the winning literal/type assertion, retained separately from
/// the text so language and typed literals never collapse into plain strings.
#[derive(Debug)]
pub struct LexicalMatch {
    pub matched: VectorMatch,
    /// Columns containing actual FTS token matches in the winning assertion.
    pub matched_fields: Vec<String>,
    /// Bounded FTS snippet with non-HTML match delimiters for safe rendering.
    pub snippet: String,
    pub language: Option<String>,
    pub datatype: Option<String>,
    pub type_iri: Option<String>,
    pub graph_id: i64,
}

impl Store {
    /// Create only the empty schema/triggers and capture a finite backfill
    /// highwater. Explicit activation, never a full-corpus startup migration.
    pub fn initialize_lexical_index(&self) -> Result<()> {
        // Derived from the facts, so a replica may build its own.
        self.as_replica_apply(|| self.initialize_lexical_index_admitted())
    }

    fn initialize_lexical_index_admitted(&self) -> Result<()> {
        // Do not re-run DDL or scan the corpus at the start of EVERY batch.
        // Successful setup is atomic, so its progress row proves it completed.
        let exists = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='lexical_progress')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        if self.lexical_index_installed()? {
            return Ok(());
        }
        if exists {
            // Preserve ROOT documents; invalidate completeness and revisit fact
            // ranges in bounded batches to add named-graph assertions.
            self.conn.execute_batch("SAVEPOINT lexical_scope_upgrade")?;
            let outcome = (|| -> Result<()> {
                self.conn.execute_batch("ALTER TABLE lexical_progress ADD COLUMN scope_version INTEGER NOT NULL DEFAULT 2; DROP TRIGGER lexical_insert; DROP TRIGGER lexical_update; DROP TRIGGER lexical_delete; DROP VIEW lexical_source;")?;
                self.conn.execute_batch(SCHEMA)?;
                self.conn.execute_batch("UPDATE lexical_progress SET cursor=0,highwater=(SELECT coalesce(max(rowid),0) FROM facts),complete=0 WHERE id=1;")?;
                Ok(())
            })();
            if outcome.is_err() {
                self.conn
                    .execute_batch("ROLLBACK TO lexical_scope_upgrade")?;
            }
            crate::store::release::release(&self.conn, "lexical_scope_upgrade")?;
            return outcome;
        }
        register(&self.conn)?;
        self.conn.execute_batch("SAVEPOINT lexical_setup")?;
        let outcome = self.conn.execute_batch(SCHEMA);
        if outcome.is_err() {
            crate::store::release::rollback_release(&self.conn, "lexical_setup")?;
        } else {
            crate::store::release::release(&self.conn, "lexical_setup")?;
        }
        outcome?;
        Ok(())
    }

    /// Whether [`Self::initialize_lexical_index`] has nothing left to create.
    /// Says nothing about the backfill.
    pub fn lexical_index_installed(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('lexical_progress', 'main')
                WHERE name='scope_version')",
            [],
            |r| r.get(0),
        )?)
    }

    /// Whether the graph-aware assertion index is backfilled and maintained.
    /// The older ROOT-only schema also had a completion bit. Check the
    /// scope version and maintenance triggers without scanning any facts.
    ///
    /// # Errors
    /// Returns an error if SQLite cannot establish the index state.
    pub fn scoped_lexical_ready(&self) -> Result<bool> {
        if !self.search_config().keyword || !self.lexical_index_installed()? {
            return Ok(false);
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM lexical_progress
                WHERE id=1 AND complete=1 AND scope_version=2)
             AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='lexical_fts')
             AND (SELECT count(*) FROM sqlite_master WHERE type='trigger' AND tbl_name='facts'
                  AND name IN ('lexical_insert','lexical_update','lexical_delete'))=3",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn lexical_progress(&self) -> Result<Option<LexicalProgress>> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='lexical_progress')",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT cursor,highwater,complete,documents FROM lexical_progress WHERE id=1",
                [],
                |r| {
                    Ok(LexicalProgress {
                        cursor: r.get(0)?,
                        highwater: r.get(1)?,
                        complete: r.get(2)?,
                        documents: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Exactly one bounded transaction. The caller releases its Store/writer
    /// guard between calls. Durable cursor + insertion triggers make retries
    /// and concurrent writes safe. Never invoked implicitly by search.
    pub fn backfill_lexical_batch(&self, batch_size: usize) -> Result<LexicalProgress> {
        self.as_replica_apply(|| self.backfill_lexical_batch_admitted(batch_size))
    }

    fn backfill_lexical_batch_admitted(&self, batch_size: usize) -> Result<LexicalProgress> {
        if !(1..=10_000).contains(&batch_size) {
            return Err(Error::InvalidValue(
                "lexical batch size must be 1..10000".into(),
            ));
        }
        self.initialize_lexical_index()?;
        self.conn.execute_batch("SAVEPOINT lexical_backfill")?;
        let outcome = (|| -> Result<()> {
            let activate_entities = !self.entity_lexical_ready()?;
            entity::initialize(self)?;
            if activate_entities {
                // Revisit an already-completed assertion index in bounded
                // ranges, only after explicit backfill activation.
                self.conn.execute_batch("UPDATE lexical_progress SET cursor=0,highwater=(SELECT coalesce(max(rowid),0) FROM facts),complete=0 WHERE id=1;")?;
            }
            let (cursor, highwater): (i64, i64) = self.conn.query_row(
                "SELECT cursor,highwater FROM lexical_progress WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let end: i64 = self.conn.query_row(
                "SELECT coalesce(max(rowid),?2) FROM (SELECT rowid FROM facts WHERE rowid>?1 AND rowid<=?2 ORDER BY rowid LIMIT ?3)",
                params![cursor,highwater,batch_size as i64], |r| r.get(0))?;
            // Count only this bounded rowid range, never the whole growing
            // index on every batch (which would make backfill quadratic).
            let previous: i64 = self.conn.query_row(
                "SELECT count(*) FROM lexical_fts WHERE rowid>?1 AND rowid<=?2",
                params![cursor, end],
                |r| r.get(0),
            )?;
            let replacement: i64 = self.conn.query_row(
                "SELECT count(*) FROM lexical_source WHERE fact_id>?1 AND fact_id<=?2",
                params![cursor, end],
                |r| r.get(0),
            )?;
            self.conn.execute(&format!(
                "INSERT OR REPLACE INTO lexical_fts(rowid,{COLUMNS}) SELECT fact_id,{COLUMNS} FROM lexical_source WHERE fact_id>?1 AND fact_id<=?2"),
                params![cursor,end])?;
            let pairs = {
                let mut stmt = self
                    .conn
                    .prepare("SELECT DISTINCT e,g FROM facts WHERE rowid>?1 AND rowid<=?2")?;
                stmt.query_map(params![cursor, end], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (eid, graph) in pairs {
                self.refresh_entity_lexical_in_graph(eid, graph, false)?;
            }
            self.conn.execute(
                "UPDATE lexical_progress SET cursor=?1, complete=(?1>=highwater), documents=documents+?2-?3 WHERE id=1",
                params![end,replacement,previous],
            )?;
            Ok(())
        })();
        if outcome.is_err() {
            crate::store::release::rollback_release(&self.conn, "lexical_backfill")?;
        } else {
            crate::store::release::release(&self.conn, "lexical_backfill")?;
        }
        outcome?;
        self.lexical_progress()?
            .ok_or_else(|| Error::Store("lexical progress disappeared".into()))
    }

    /// Derived data only; removes triggers before dropping their target.
    pub fn drop_lexical_index(&self) -> Result<()> {
        self.conn.execute_batch("SAVEPOINT lexical_drop")?;
        entity::drop_index(self)?;
        let dropped = self.conn.execute_batch("DROP TRIGGER IF EXISTS lexical_insert; DROP TRIGGER IF EXISTS lexical_update; DROP TRIGGER IF EXISTS lexical_delete; DROP VIEW IF EXISTS lexical_source; DROP TABLE IF EXISTS lexical_fts; DROP TABLE IF EXISTS lexical_progress;");
        if dropped.is_err() {
            crate::store::release::rollback_release(&self.conn, "lexical_drop")?;
            dropped?;
        }
        crate::store::release::release(&self.conn, "lexical_drop")?;
        Ok(())
    }
}

mod entity;
pub(crate) mod rank_bound;
mod search;
pub(crate) mod shared;
pub use rank_bound::KeywordBound;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod entity_tests;

#[cfg(test)]
mod migration_tests;

#[cfg(test)]
mod field_tests;
