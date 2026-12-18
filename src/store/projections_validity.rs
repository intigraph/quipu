//! Projection validity tokens: a change watermark per (projection, graph).
//!
//! A `rows` listing pages through a projection, and each page is its own read
//! snapshot. When the store moves between pages, a client could not tell
//! whether the rows it already holds are still the rows a fresh read would
//! return, so it restarted. With `validity = true` on the declaration, the same
//! triggers that keep the projection table current also bump a counter row for
//! the graph they touched, inside the writing transaction. A page reports the
//! counters of its selected graphs as one opaque `validity` token. Two pages
//! with the same token read identical projection rows for those graphs, so
//! they splice even when their `tx` differs.
//!
//! The token is conservative. Any write to a projected predicate in a graph
//! bumps that graph's counter, whether or not a row actually changed, and every
//! build or rebuild bumps the projection's epoch. A false "changed" costs a
//! re-read; an equal token is never issued for different rows.
//!
//! No snapshot is retained between requests. The cost is one indexed upsert per
//! projected fact write and one row per (projection, graph).

use serde_json::{Value as JsonValue, json};

use rusqlite::OptionalExtension;

use super::aggregate::ScopeInput;
use super::*;

/// The graph id that holds a projection's build epoch. Graph ids are ROOT (0)
/// or interned term ids (positive), so -1 never names a graph.
const EPOCH_ROW: i64 = -1;

const CREATE_VERSIONS: &str = "CREATE TABLE IF NOT EXISTS projection_versions (
     name TEXT NOT NULL, g INTEGER NOT NULL, v INTEGER NOT NULL,
     PRIMARY KEY (name, g)) WITHOUT ROWID;
     CREATE TRIGGER IF NOT EXISTS projection_version_deleted
     AFTER DELETE ON projection_versions WHEN OLD.g >= 0 BEGIN
         UPDATE projection_versions SET v = v + 1 WHERE name = OLD.name AND g = -1;
     END;";

/// The trigger statement that marks graph `g` (an SQL expression such as
/// `NEW.g`) of projection `name` as changed. Empty when validity is off, so a
/// projection without it keeps its trigger body exactly as before.
pub(super) fn bump_sql(def: &ProjectionConfig, g: &str) -> String {
    if !def.validity {
        return String::new();
    }
    version_upsert(&def.name, g)
}

/// Shared by projection triggers and bulk delete. Callers validate the
/// projection identifier and supply a fixed graph expression.
pub(in crate::store) fn version_upsert(name: &str, g: &str) -> String {
    format!(
        " INSERT INTO projection_versions (name, g, v) VALUES ('{name}', {g}, 1) \
         ON CONFLICT (name, g) DO UPDATE SET v = v + 1;"
    )
}

/// Seed existing rows and advance the epoch on build or repair. The delete
/// trigger also advances it immediately on counter loss: a fact write can
/// recreate that counter before the next install. If the epoch itself was
/// lost, starting again at a fixed value would replay old tokens.
pub(super) fn install_versions(
    tx: &rusqlite::Transaction<'_>,
    name: &str,
    rebuilt: bool,
) -> Result<()> {
    tx.execute_batch(CREATE_VERSIONS)?;
    let seeded = tx.execute(
        &format!(
            "INSERT OR IGNORE INTO projection_versions (name, g, v) \
             SELECT ?1, g, 1 FROM {} GROUP BY g",
            table(name)
        ),
        [name],
    )?;
    tx.execute(
        "INSERT INTO projection_versions (name, g, v) VALUES (?1, ?2, random()) \
         ON CONFLICT (name, g) DO UPDATE SET v = v + 1 WHERE ?3",
        params![name, EPOCH_ROW, rebuilt || seeded > 0],
    )?;
    Ok(())
}

impl Store {
    /// The validity token of the selected graphs of a projection, read in the
    /// caller's snapshot. `None` when the declaration does not maintain one,
    /// or when its counters are missing (a store built before they existed):
    /// the caller then has no proof and re-reads in full.
    pub(super) fn validity_token(
        &self,
        def: &ProjectionConfig,
        graph: &str,
        graphs: &[&str],
    ) -> Result<Option<String>> {
        if !def.validity {
            return Ok(None);
        }
        let exists: i64 = self.conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'projection_versions'",
            [],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Ok(None);
        }
        let read = |g: i64| -> Result<Option<i64>> {
            Ok(self
                .conn
                .query_row(
                    "SELECT v FROM projection_versions WHERE name = ?1 AND g = ?2",
                    params![def.name, g],
                    |r| r.get(0),
                )
                .optional()?)
        };
        let Some(epoch) = read(EPOCH_ROW)? else {
            return Ok(None);
        };
        let mut parts = vec![format!("v1:{epoch}")];
        let named = if graphs.is_empty() {
            std::slice::from_ref(&graph)
        } else {
            graphs
        };
        for iri in named {
            let g = if iri.trim().is_empty() || *iri == crate::schema::ROOT_GRAPH_IRI {
                Some(crate::schema::ROOT_GRAPH)
            } else {
                self.lookup(iri)?
            };
            // An unknown graph has no rows and no counter: 0. Its first
            // projected write interns it and bumps its counter to 1 or more.
            let v = match g {
                Some(g) => match read(g)? {
                    Some(v) => v,
                    None => {
                        let populated: bool = self.conn.query_row(
                            &format!(
                                "SELECT EXISTS(SELECT 1 FROM {} WHERE g = ?1)",
                                table(&def.name)
                            ),
                            [g],
                            |r| r.get(0),
                        )?;
                        if populated {
                            return Ok(None);
                        }
                        0
                    }
                },
                None => 0,
            };
            parts.push(v.to_string());
        }
        Ok(Some(parts.join(".")))
    }

    /// `{"validity", "tx"}` for the selected graphs, from one read snapshot:
    /// the cheap check a client makes before reusing pages it already holds.
    /// `validity` is `null` when the projection does not maintain a token.
    pub fn projection_validity(
        &self,
        def: &ProjectionConfig,
        graph: &str,
        graphs: &[&str],
    ) -> Result<JsonValue> {
        let read = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        // Refuses an uninstalled or stale declaration, and more than 4 graphs.
        self.projection_scope(
            def,
            &ScopeInput {
                graph,
                graphs,
                key_in: &[],
                filters: &[],
                since: None,
                until: None,
            },
        )?;
        let answer = json!({
            "validity": self.validity_token(def, graph, graphs)?,
            "tx": self.latest_tx_id()?,
        });
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(answer)
    }
}
