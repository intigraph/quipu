//! Reader-pool composition mirrors an already initialized writer's mounts.
use super::{Store, alias, attach};
use crate::{Error, Result};

impl Store {
    /// Open an existing store and its attachments on read-only file handles.
    /// The writer must already have registered the attached graphs. No schema
    /// migration or graph registration runs here; only TEMP aliases are built.
    ///
    /// # Errors
    /// Refuses writable attachment declarations, collisions, missing files or
    /// incompatible schemas, just as the writer's composition does.
    pub fn open_read_only_with_attachments(
        path: &str,
        mounts: &[attach::Attachment],
    ) -> Result<Self> {
        Self::open_checked_reader(path, mounts, |_| Ok(()))
    }

    /// Open one reader of this writer's own pool: the same attachments, on
    /// read-only file handles, under the same startup admission. A handle
    /// without an admission shares none, so on an enrolled file its readers
    /// refuse every ownership check, as the handle itself does. A revocation
    /// seen by any of them revokes them all.
    ///
    /// # Errors
    /// As [`Self::open_read_only_with_attachments`], and when this writer is
    /// admitted and `path` is not its own file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_pool_reader(&self, path: &str) -> Result<Self> {
        let mut reader = Self::open_read_only_with_attachments(path, self.attachments())?;
        self.share_admission_with(&mut reader)?;
        Ok(reader)
    }

    /// Check mounts before building any derived state from them.
    pub(crate) fn open_checked_reader(
        path: &str,
        mounts: &[attach::Attachment],
        check: impl FnOnce(&Store) -> Result<()>,
    ) -> Result<Self> {
        let mut store = Self::open_read_only(path)?;
        if mounts.is_empty() {
            return Ok(store);
        }
        if mounts.iter().any(|a| !a.read_only) {
            return Err(Error::Store("reader attachments must be read-only".into()));
        }
        attach::attach_all(&store.conn, mounts)?;
        check(&store)?;
        attach::verify_attached_schema(&store.conn, mounts, store.local_term_space()?)?;
        store.facts_source = attach::build_facts_source(&store.conn, mounts)?;
        store.resolve_sql = attach::build_resolve_sql(mounts);
        store.attached_graphs = attach::attached_graph_ids(&store.conn, mounts)?;
        store.pack_manifests = attach::attached_pack_manifests(&store.conn, mounts)?;
        // query_only also blocks TEMP writes. Main and attachments remain
        // SQLITE_OPEN_READ_ONLY while this connection-local map is prepared.
        store.conn.execute_batch("PRAGMA query_only=OFF")?;
        let aliases = alias::build_term_alias(&store.conn, mounts);
        store.conn.execute_batch("PRAGMA query_only=ON")?;
        aliases?;
        store.attachments = mounts.to_vec();
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_readers_keep_all_files_read_only_and_see_later_wal_terms() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home.db");
        let layer = dir.path().join("layer.db");
        let home = home.to_str().unwrap();
        let layer = layer.to_str().unwrap();
        Store::open(home).unwrap();
        let mut graph = Store::create_in_space(layer, 1).unwrap();
        let g = graph.graph_create("urn:example:graph").unwrap();
        let mounts = [attach::Attachment::read_only("library", layer)];
        let _writer = Store::open_with_attachments(home, &mounts).unwrap();
        let reader = Store::open_read_only_with_attachments(home, &mounts).unwrap();
        for table in ["main.terms", "library.terms"] {
            assert!(
                reader
                    .conn
                    .execute(
                        &format!("INSERT INTO {table}(iri) VALUES ('urn:denied')"),
                        []
                    )
                    .is_err()
            );
        }
        assert!(
            reader
                .conn
                .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
                .unwrap()
        );
        let query = "SELECT ?s ?o FROM <urn:example:graph> WHERE { ?s <urn:example:related> ?o }";
        assert_eq!(
            crate::tool_query(&reader, &serde_json::json!({"query":query})).unwrap()["count"],
            0
        );
        let datum = crate::Datum {
            entity: graph.intern("urn:example:new").unwrap(),
            attribute: graph.intern("urn:example:related").unwrap(),
            value: crate::Value::Ref(graph.intern("urn:example:target").unwrap()),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            op: crate::Op::Assert,
        };
        graph
            .transact_to_graph(&[datum], "2026-01-01T00:00:00Z", None, None, g)
            .unwrap();
        let out =
            crate::tool_query(&reader, &serde_json::json!({"query":query,"verbose":true})).unwrap();
        assert_eq!(out["rows"][0]["s"], "urn:example:new", "{out}");
        assert_eq!(out["rows"][0]["o"], "urn:example:target", "{out}");
    }
}
