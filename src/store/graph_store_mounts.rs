//! Graph-store ownership gates share the ordinary attachment write boundary.
use super::Store;
use crate::{Error, Result};
use rusqlite::{OptionalExtension, params};

impl Store {
    pub(crate) fn configure_graph_stores(
        &mut self,
        declared: &[crate::config::GraphStoreConfig],
    ) -> Result<()> {
        // One logical graph has exactly one source. In particular, do not merge
        // pre-existing home facts into a graph now declared externally owned.
        for owner in declared {
            for id in self.lookup_all(&owner.graph)? {
                let source: Option<Option<String>> = self
                    .conn
                    .query_row("SELECT source FROM main.graphs WHERE g=?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()?;
                let local_facts = self
                    .conn
                    .prepare("SELECT 1 FROM main.facts WHERE g=?1 LIMIT 1")?
                    .exists([id])?;
                if local_facts || source.is_some_and(|s| s.as_deref() != Some(&owner.alias)) {
                    return Err(Error::InvalidValue(format!(
                        "graph {} already has another source; cannot mount graph store {}",
                        owner.graph, owner.alias
                    )));
                }
            }
        }
        self.graph_stores = declared.to_vec();
        Ok(())
    }

    pub(crate) fn assert_graph_store_writable(&self, iri: &str) -> Result<()> {
        if let Some(owner) = self.graph_stores.iter().find(|s| s.graph == iri) {
            return Err(Error::Store(format!(
                "graph {iri} is owned by graph store {}",
                owner.alias
            )));
        }
        Ok(())
    }

    /// Refuse a write aimed at a graph that lives in an attached database.
    ///
    /// **This is the only mechanism covering this case** — it reads like a
    /// third redundant layer and is not. `mode=ro` stops a write to the
    /// attached FILE, and unqualified table names route writes to `main`; but
    /// routing to `main` is precisely what makes this defect. Measured with
    /// this check removed: the write succeeds, one row lands in `main.facts`
    /// carrying the attached graph's id, the attached file is untouched, and
    /// every composed query then reads a local fact as though the layer had
    /// supplied it. Nothing errors anywhere.
    ///
    /// # Errors
    /// [`Error::Store`] naming the graph and the attachment that owns it.
    pub fn assert_graph_is_writable(&self, graph: i64) -> Result<()> {
        if graph == crate::schema::ROOT_GRAPH {
            return Ok(());
        }
        if !self.graph_stores.is_empty() {
            self.assert_graph_store_writable(&self.graph_display_name(graph))?;
        }
        // Frozen first (deep freeze): a frozen graph's rows have been
        // relocated into a read-only pack, and a local write tagged with its
        // id would sit BESIDE the archive — read as if the archive supplied
        // it, exactly the failure the attached-source check below stops.
        // Checked unconditionally (not gated on attachments) so the refusal
        // holds even mid-freeze or with the pack temporarily absent.
        let row: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT lifecycle, source FROM main.graphs WHERE g = ?1",
                params![graph],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((lifecycle, source)) = row else {
            return Ok(());
        };
        if lifecycle.as_deref() == Some("frozen") {
            let iri = self.graph_display_name(graph);
            return Err(Error::Store(format!(
                "refusing to write to graph '{iri}': it is FROZEN — its rows \
                 live in a read-only archive pack. Thaw it first: \
                 `quipu graph thaw {iri}`."
            )));
        }
        if let Some(alias) = source {
            return Err(Error::Store(format!(
                "refusing to write to graph {graph}: it belongs to the attached \
                 database {alias:?}, which is mounted read-only and is another \
                 owner's artifact. Write to a local graph instead."
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "graph_store_mounts_tests.rs"]
mod tests;
