//! An explicit, additive search-default migration; no fact or identity changes.
use rusqlite::Connection;

use super::Store;
use crate::{Error, Result};

fn has_table(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn read_policy(conn: &Connection) -> Result<(&'static str, &'static str)> {
    if !has_table(conn, "search_default_policy")? {
        if has_table(conn, "facts")? {
            // A read-only/immutable legacy store is recognized without DDL.
            return Ok(("root", "legacy_unmarked_store"));
        }
        return Err(Error::Store("search default policy is unavailable".into()));
    }
    let mut statement = conn.prepare("SELECT id,policy FROM main.search_default_policy LIMIT 2")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(Error::Store("missing search default policy".into()));
    };
    let id: i64 = row.get(0)?;
    let policy: String = row.get(1)?;
    if id != 1 || rows.next()?.is_some() {
        return Err(Error::Store(
            "invalid search default policy cardinality".into(),
        ));
    }
    match policy.as_str() {
        "all" => Ok(("all", "store_default")),
        "legacy-root" => Ok(("root", "store_legacy_compatibility")),
        _ => Err(Error::Store("invalid search default policy".into())),
    }
}

/// Schema creation and the first default choice share the same writer lock.
/// Concurrent opens cannot mistake newly-created facts for an older store.
pub(super) fn initialize_schema(conn: &Connection) -> Result<bool> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result: Result<bool> = (|| {
        let existing = has_table(conn, "facts")?;
        conn.execute_batch(crate::schema::INIT_SQL)?;
        if !has_table(conn, "search_default_policy")? {
            conn.execute_batch(
                "CREATE TABLE search_default_policy (
                    id INTEGER PRIMARY KEY CHECK(id=1),
                    policy TEXT NOT NULL CHECK(policy IN ('all','legacy-root'))
                )",
            )?;
            conn.execute(
                "INSERT INTO main.search_default_policy(id,policy) VALUES(1,?1)",
                [if existing { "legacy-root" } else { "all" }],
            )?;
        }
        read_policy(conn)?;
        Ok(!existing)
    })();
    let fresh = match result {
        Ok(fresh) => fresh,
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(error);
        }
    };
    if let Err(error) = conn.execute_batch("COMMIT") {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(error.into());
    }
    Ok(fresh)
}

impl Store {
    /// True only when this handle created the fact schema under the startup
    /// writer transaction. Existing files/schema and concurrent openers cannot
    /// be mistaken for the creating handle. This does not activate any index.
    #[must_use]
    pub fn created_fact_schema(&self) -> bool {
        self.created_fact_schema
    }

    /// Resolve intent, never infer it from a UUID, FTS layout, or config age.
    pub(crate) fn default_search_graph_scope(&self) -> Result<(&'static str, &'static str)> {
        let config = self.search_config();
        if !config.default_graphs.is_empty() {
            if config.default_graph_scope.is_some() {
                return Err(Error::InvalidValue(
                    "search.default_graphs and search.default_graph_scope are mutually exclusive"
                        .into(),
                ));
            }
            return Ok(("list", "configuration"));
        }
        match config.default_graph_scope.as_deref() {
            Some("all") => Ok(("all", "configuration")),
            Some("root") => Ok(("root", "configuration")),
            Some(_) => Err(Error::InvalidValue(
                "search.default_graph_scope must be all or root".into(),
            )),
            None => {
                let policy = read_policy(&self.conn)?;
                if config.parallel && policy.0 == "root" && policy.1 != "legacy_unmarked_store" {
                    Ok(("all", "parallel_default"))
                } else {
                    Ok(policy)
                }
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn concurrent_initializers_make_one_fresh_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("concurrent.db");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let conn = Connection::open(path).unwrap();
                    conn.busy_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    barrier.wait();
                    let fresh = initialize_schema(&conn).unwrap();
                    assert_eq!(read_policy(&conn).unwrap(), ("all", "store_default"));
                    fresh
                })
            })
            .collect();
        let fresh_count = workers
            .into_iter()
            .map(|worker| usize::from(worker.join().unwrap()))
            .sum::<usize>();
        assert_eq!(fresh_count, 1);
    }

    #[test]
    fn reopening_an_unindexed_store_does_not_enable_fts_on_vector_write() {
        use crate::vector::KnowledgeVectorStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let fresh = Store::open(path.to_str().unwrap()).unwrap();
        assert!(fresh.created_fact_schema());
        assert!(fresh.search_config().keyword);
        assert!(fresh.lexical_progress().unwrap().is_none());
        drop(fresh);
        let existing = Store::open(path.to_str().unwrap()).unwrap();
        assert!(!existing.created_fact_schema());
        assert!(!existing.search_config().keyword);
        let entity = existing.intern("urn:existing-vector").unwrap();
        existing
            .embed_entity(
                entity,
                "existing vector",
                &[1.0, 0.0],
                "2026-01-01T00:00:00Z",
            )
            .unwrap();
        assert_eq!(existing.vector_count().unwrap(), 1);
        assert!(existing.lexical_progress().unwrap().is_none());
    }

    #[test]
    fn failed_initialization_rolls_back_schema_and_policy_together() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE facts (unsupported INTEGER)")
            .unwrap();
        assert!(initialize_schema(&conn).is_err());
        assert!(conn.is_autocommit());
        assert!(!has_table(&conn, "search_default_policy").unwrap());
        assert!(!has_table(&conn, "transactions").unwrap());
        assert!(has_table(&conn, "facts").unwrap());
    }
}
