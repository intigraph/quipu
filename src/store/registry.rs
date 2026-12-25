//! Bitemporal shapes/ontologies registries (quipu #71) — close, don't
//! overwrite.
//!
//! Split from `mod.rs` (quipu-bu3). `shapes` and `ontologies` have identical
//! schemas and the identical problem, so they share one versioned
//! implementation rather than two that can drift.

use rusqlite::params;

use super::{AsOf, Store};
use crate::error::Result;

#[cfg(test)]
#[path = "key_shape_edit_tests.rs"]
mod key_shape_edit_tests;

impl Store {
    /// OWL snapshot reconstruction owns an empty private store and one copy
    /// transaction. It copies retained ontology rows without invoking a live
    /// lifecycle commit or installing mapping admission state.
    #[cfg(feature = "owl")]
    pub(crate) fn load_snapshot_ontology(
        &self,
        name: &str,
        turtle: &str,
        timestamp: &str,
    ) -> Result<()> {
        let transaction = self.get_transaction(self.latest_tx_id()?)?;
        if self.conn.is_autocommit()
            || transaction.as_ref().and_then(|tx| tx.source.as_deref()) != Some("owl:snapshot")
            || self
                .conn
                .prepare("SELECT 1 FROM shape_mapping_state LIMIT 1")?
                .exists([])?
            || self
                .conn
                .prepare("SELECT 1 FROM shape_mapping_pins LIMIT 1")?
                .exists([])?
        {
            return Err(crate::Error::InvalidValue(
                "ontology copy requires an unadmitted private OWL snapshot transaction".into(),
            ));
        }
        self.load_versioned("ontologies", name, turtle, timestamp)?;
        self.emit_registry_event("ontology.loaded", name, timestamp)
    }

    // -- Shape storage --

    /// Store a named SHACL shape graph, **closing** any prior version
    /// (quipu #71).
    ///
    /// The prior open row's `valid_to` is set to `timestamp`, so the two
    /// versions form an adjacent, gapless pair and an as-of read lands on
    /// exactly one. Emits a `shapes.loaded` event carrying the tx watermark —
    /// before this, the audit spine had **no record that the rules changed**.
    pub fn load_shapes(&mut self, name: &str, turtle: &str, timestamp: &str) -> Result<()> {
        self.mapping_registry_change(
            crate::shape_mapping::RegistryKind::Shapes,
            name,
            Some(turtle),
            timestamp,
        )
        .map(|_| ())
    }

    /// [`Self::load_shapes`] inside the caller's open transaction (a schema
    /// proposal's migration savepoint, its dry run, or an atomic DataBook
    /// import). Refuses a load that
    /// would have to flag a decided mapping; see
    /// [`Self::mapping_registry_change_enclosed`].
    pub(crate) fn load_shapes_enclosed(
        &self,
        name: &str,
        turtle: &str,
        timestamp: &str,
    ) -> Result<()> {
        self.refuse_unusable_rules(name, turtle)?;
        self.mapping_registry_change_enclosed(
            crate::shape_mapping::RegistryKind::Shapes,
            name,
            Some(turtle),
            timestamp,
        )
        .map(|_| ())
    }

    /// Close a stored shape graph's current version. **Never deletes** — the
    /// history stays queryable, which is the whole point of #71.
    pub fn remove_shapes(&mut self, name: &str) -> Result<bool> {
        self.mapping_registry_change(
            crate::shape_mapping::RegistryKind::Shapes,
            name,
            None,
            &crate::time::now_iso(),
        )
    }

    /// Get the CURRENT stored shapes as a list of (name, turtle, `loaded_at`).
    ///
    /// Open rows only, so this returns exactly what it returned before #71.
    pub fn list_shapes(&self) -> Result<Vec<(String, String, String)>> {
        self.list_versioned("shapes", None)
    }

    /// The stored shapes as they stood at `as_of` (quipu #71).
    pub fn list_shapes_as_of(&self, as_of: &AsOf) -> Result<Vec<(String, String, String)>> {
        self.list_versioned("shapes", Some(as_of))
    }

    /// Get all stored shapes concatenated as a single Turtle string.
    pub fn get_combined_shapes(&self) -> Result<Option<String>> {
        Self::combine_shapes(&self.list_shapes()?)
    }

    /// The combined shapes as they stood at `as_of` — the `as_of` twin
    /// `POST /validate` and the MCP tool use to validate against a prior
    /// version's semantics.
    pub fn get_combined_shapes_as_of(&self, as_of: &AsOf) -> Result<Option<String>> {
        Self::combine_shapes(&self.list_shapes_as_of(as_of)?)
    }

    pub(crate) fn combine_shapes(rows: &[(String, String, String)]) -> Result<Option<String>> {
        if rows.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            rows.iter()
                .map(|(_, turtle, _)| turtle.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        ))
    }

    // -- Shared bitemporal registry mechanics (quipu #71) --
    //
    // `shapes` and `ontologies` have identical schemas and the identical
    // problem, so they get one implementation rather than two that can drift.

    /// Close the open row for `name`, then insert a new open row.
    pub(super) fn load_versioned(
        &self,
        table: &str,
        name: &str,
        turtle: &str,
        timestamp: &str,
    ) -> Result<()> {
        let digest = crate::shape_mapping::canonical_shape_digest(turtle)?;
        // These rows decide what every later write is validated against.
        self.ensure_ownership_writable()?;
        let tx = self.latest_tx_id()?;
        self.conn
            .execute_batch(&format!("SAVEPOINT quipu_load_{table}"))?;
        let result = (|| -> Result<()> {
            // Close strictly-earlier open versions. `valid_from < ?ts` matters:
            // a reload at the SAME instant must not close itself into a
            // zero-width window and then collide on the primary key.
            self.conn.execute(
                &format!(
                    "UPDATE {table} SET valid_to = ?2 \
                     WHERE name = ?1 AND valid_to IS NULL AND valid_from < ?2"
                ),
                params![name, timestamp],
            )?;
            // Before the delete below: the replaced version may be the newest
            // row, whose rowid SQLite would hand out again. Readers tell shape
            // histories apart by it (see `compact::shared`).
            let rowid = (table == "shapes")
                .then(|| crate::compact::shared::next_rowid(self))
                .transpose()?;
            // A reload at the same instant REPLACES that instant's version —
            // there is no meaningful ordering within one timestamp.
            self.conn.execute(
                &format!("DELETE FROM {table} WHERE name = ?1 AND valid_from = ?2"),
                params![name, timestamp],
            )?;
            self.conn.execute(
                &format!(
                    "INSERT INTO {table} \
                     (rowid, name, turtle, loaded_at, valid_from, valid_to, tx, digest) \
                     VALUES (?6, ?1, ?2, ?3, ?3, NULL, ?4, ?5)"
                ),
                params![name, turtle, timestamp, tx, digest, rowid],
            )?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                crate::store::release::release(&self.conn, &format!("quipu_load_{table}"))?;
                Ok(())
            }
            Err(e) => {
                let _ = crate::store::release::rollback_release(
                    &self.conn,
                    &format!("quipu_load_{table}"),
                );
                Err(e)
            }
        }
    }

    /// Close the open row for `name`. Returns whether one was open.
    pub(super) fn close_versioned(&self, table: &str, name: &str, timestamp: &str) -> Result<bool> {
        self.ensure_ownership_writable()?;
        let affected = self.conn.execute(
            &format!("UPDATE {table} SET valid_to = ?2 WHERE name = ?1 AND valid_to IS NULL"),
            params![name, timestamp],
        )?;
        Ok(affected > 0)
    }

    /// Rows in effect now (`as_of = None`) or at a point in time / transaction.
    ///
    /// A row is in effect at `valid_at` when `valid_from <= valid_at` and it is
    /// either still open or closed strictly after — the half-open interval that
    /// makes adjacent versions unambiguous.
    fn list_versioned(
        &self,
        table: &str,
        as_of: Option<&AsOf>,
    ) -> Result<Vec<(String, String, String)>> {
        let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = match as_of {
            None => (
                format!(
                    "SELECT name, turtle, loaded_at FROM {table} \
                     WHERE valid_to IS NULL ORDER BY name"
                ),
                vec![],
            ),
            Some(AsOf {
                valid_at: Some(at), ..
            }) => (
                format!(
                    "SELECT name, turtle, loaded_at FROM {table} \
                     WHERE valid_from <= ?1 AND (valid_to IS NULL OR valid_to > ?1) \
                     ORDER BY name"
                ),
                vec![Box::new(at.clone())],
            ),
            Some(AsOf { tx: Some(t), .. }) => (
                format!(
                    "SELECT name, turtle, loaded_at FROM {table} t1 \
                     WHERE t1.tx <= ?1 AND NOT EXISTS ( \
                         SELECT 1 FROM {table} t2 \
                         WHERE t2.name = t1.name AND t2.tx <= ?1 AND t2.valid_from > t1.valid_from \
                     ) ORDER BY name"
                ),
                vec![Box::new(*t)],
            ),
            Some(_) => (
                format!(
                    "SELECT name, turtle, loaded_at FROM {table} \
                     WHERE valid_to IS NULL ORDER BY name"
                ),
                vec![],
            ),
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(AsRef::as_ref).collect();
        let mut out = Vec::new();
        let mut rows = stmt.query(refs.as_slice())?;
        while let Some(row) = rows.next()? {
            out.push((row.get(0)?, row.get(1)?, row.get(2)?));
        }
        Ok(out)
    }

    /// Append a registry-change event so the audit spine records that the rules
    /// moved. Carries the tx watermark, which is what makes an `as_of_tx`
    /// replay able to ask "which shapes were in force then".
    /// `pub(crate)` since quipu-gp5: the fork registry (`store::forks`) records
    /// `fork.created`/`fork.promoted`/`fork.dropped` through the same spine.
    pub(crate) fn emit_registry_event(
        &self,
        event_type: &str,
        name: &str,
        timestamp: &str,
    ) -> Result<()> {
        self.emit_registry_event_with(event_type, name, timestamp, serde_json::json!({}))
    }

    /// [`Self::emit_registry_event`] with extra payload fields.
    pub(crate) fn emit_registry_event_with(
        &self,
        event_type: &str,
        name: &str,
        timestamp: &str,
        extra: serde_json::Value,
    ) -> Result<()> {
        let tx = self.latest_tx_id()?;
        let mut payload = serde_json::json!({ "name": name, "tx": tx });
        if let (Some(p), serde_json::Value::Object(x)) = (payload.as_object_mut(), extra) {
            p.extend(x);
        }
        self.conn.execute(
            "INSERT INTO events (type, ts, subject, group_id, tx_id, payload) \
             VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
            params![event_type, timestamp, name, tx, payload.to_string()],
        )?;
        Ok(())
    }

    // -- Ontology storage --

    /// Store a named OWL ontology, **closing** any prior version (quipu #71).
    pub fn load_ontology(&mut self, name: &str, turtle: &str, timestamp: &str) -> Result<()> {
        self.mapping_registry_change(
            crate::shape_mapping::RegistryKind::Ontologies,
            name,
            Some(turtle),
            timestamp,
        )
        .map(|_| ())
    }

    /// Close a stored ontology's current version. **Never deletes** — history
    /// stays queryable.
    pub fn remove_ontology(&mut self, name: &str) -> Result<bool> {
        self.mapping_registry_change(
            crate::shape_mapping::RegistryKind::Ontologies,
            name,
            None,
            &crate::time::now_iso(),
        )
    }

    /// The stored ontologies as they stood at `as_of` (quipu #71).
    pub fn list_ontologies_as_of(&self, as_of: &AsOf) -> Result<Vec<(String, String, String)>> {
        self.list_versioned("ontologies", Some(as_of))
    }

    /// Get all stored ontologies as a list of (name, turtle, `loaded_at`).
    pub fn list_ontologies(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, turtle, loaded_at FROM ontologies WHERE valid_to IS NULL ORDER BY name",
        )?;
        let mut ontologies = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            ontologies.push((row.get(0)?, row.get(1)?, row.get(2)?));
        }
        Ok(ontologies)
    }

    /// Get all stored ontologies concatenated as a single Turtle string.
    pub fn get_combined_ontologies(&self) -> Result<Option<String>> {
        let ontologies = self.list_ontologies()?;
        if ontologies.is_empty() {
            return Ok(None);
        }
        let combined = ontologies
            .iter()
            .map(|(_, turtle, _)| turtle.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok(Some(combined))
    }
}
