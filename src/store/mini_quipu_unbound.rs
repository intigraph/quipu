//! Standalone proposal stores. No home identity, cut or catalog is invented.
use super::{StoreCursor, file, writable};
use crate::{Result, Store, mini_quipu_refusal::Refusal};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

/// Persisted local proposal identity, deliberately distinct from a home fork.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnboundEntry {
    /// Local configuration key, not home authority.
    pub owner: String,
    /// Proposal name.
    pub name: String,
    /// Fresh store identity.
    pub store_id: String,
    /// Fresh store epoch.
    pub log_epoch: String,
    /// Permitted proposal graphs.
    pub writable: Vec<String>,
    /// Creation time.
    pub created_at: String,
}

fn invalid() -> crate::Error {
    Refusal::WrongOwner.error("invalid standalone proposal identity")
}

/// An empty-base mini that can hold local proposals but cannot merge at home.
pub struct UnboundMini {
    store: Store,
    entry: UnboundEntry,
}

impl UnboundMini {
    /// Create a fresh confined file, with no home reads or base copy.
    pub fn create(
        directory: &Path,
        filename: &str,
        owner: &str,
        name: &str,
        graphs: &[String],
        timestamp: &str,
    ) -> Result<Self> {
        if owner.is_empty()
            || name.is_empty()
            || timestamp.is_empty()
            || graphs.is_empty()
            || graphs.len() > 256
            || graphs.iter().collect::<BTreeSet<_>>().len() != graphs.len()
            || graphs.iter().any(|g| !super::super::exact(g))
        {
            return Err(invalid());
        }
        let path = file::private_confined(directory, filename)?;
        let mut fresh = file::Fresh::admit(&path)?;
        let result = (|| {
            let store = fresh.open_in_space(0)?;
            let entry = UnboundEntry {
                owner: owner.into(),
                name: name.into(),
                store_id: store.store_id()?,
                log_epoch: store.log_epoch()?,
                writable: graphs.to_vec(),
                created_at: timestamp.into(),
            };
            let tx = store.conn.unchecked_transaction()?;
            tx.execute_batch(
                "CREATE TABLE mini_quipu_unbound (
                id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL CHECK(version=1),
                entry TEXT NOT NULL);
                CREATE TABLE mini_quipu_proposal_graphs (g INTEGER PRIMARY KEY);",
            )?;
            tx.execute(
                "INSERT INTO mini_quipu_unbound VALUES (1,1,?1)",
                [serde_json::to_string(&entry).map_err(|_| invalid())?],
            )?;
            for graph in graphs {
                let g = super::graph_id(&store, graph)?;
                tx.execute("INSERT INTO mini_quipu_proposal_graphs VALUES (?1)", [g])?;
            }
            tx.execute_batch(
                "CREATE TRIGGER mini_proposal_insert BEFORE INSERT ON facts
                WHEN NEW.g NOT IN (SELECT g FROM mini_quipu_proposal_graphs)
                BEGIN SELECT RAISE(ABORT, 'unbound mini graph is not writable'); END;
                CREATE TRIGGER mini_proposal_update BEFORE UPDATE ON facts
                WHEN NEW.g NOT IN (SELECT g FROM mini_quipu_proposal_graphs)
                BEGIN SELECT RAISE(ABORT, 'unbound mini graph is not writable'); END;",
            )?;
            for table in ["mini_quipu_unbound", "mini_quipu_proposal_graphs"] {
                for op in ["INSERT", "UPDATE", "DELETE"] {
                    tx.execute_batch(&format!(
                        "CREATE TRIGGER keep_{table}_{op} BEFORE {op} ON {table}
                        BEGIN SELECT RAISE(ABORT, 'standalone identity is immutable'); END;"
                    ))?;
                }
            }
            tx.commit()?;
            Ok(Self { store, entry })
        })();
        if result.is_err() && fresh.cleanup().is_err() {
            return Err(Refusal::CleanupUnknown.error("standalone creation cleanup unproved"));
        }
        result
    }

    fn inspect(path: &Path) -> Result<Self> {
        let store = Store::open_cold_read_only(path)?;
        let encoded: String = store
            .conn
            .query_row(
                "SELECT entry FROM mini_quipu_unbound WHERE id=1 AND version=1",
                [],
                |r| r.get(0),
            )
            .map_err(|_| invalid())?;
        let entry: UnboundEntry = serde_json::from_str(&encoded).map_err(|_| invalid())?;
        if entry.store_id != store.store_id()? || entry.log_epoch != store.log_epoch()? {
            return Err(invalid());
        }
        Ok(Self { store, entry })
    }

    /// Inspect a cold proposal without migrations or filesystem writes.
    pub fn open_read_only(path: &Path, owner: &str, name: &str) -> Result<Self> {
        let mini = Self::inspect(path)?;
        if mini.entry.owner != owner || mini.entry.name != name {
            return Err(invalid());
        }
        Ok(mini)
    }

    /// Open an existing proposal for local writes, never creating a missing file.
    pub fn open(path: &Path, owner: &str, name: &str) -> Result<Self> {
        let entry = Self::open_read_only(path, owner, name)?.entry;
        let store = writable::open_store(
            path,
            |path| {
                let mini = Self::open_read_only(path, owner, name)?;
                if mini.entry != entry {
                    return Err(invalid());
                }
                Ok(mini.store)
            },
            || {},
        )?;
        Ok(Self { store, entry })
    }

    /// Local identity; it grants no home authority.
    pub fn entry(&self) -> &UnboundEntry {
        &self.entry
    }

    /// Read the proposal store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Current local cursor.
    pub fn head(&self) -> Result<StoreCursor> {
        StoreCursor::head(&self.store)
    }

    /// Write through the ordinary store pipeline. SQL also enforces membership.
    pub fn transact(
        &mut self,
        graph: &str,
        datums: &[crate::store::Datum],
        timestamp: &str,
        actor: Option<&str>,
    ) -> Result<i64> {
        if !self.entry.writable.iter().any(|g| g == graph) {
            return Err(invalid());
        }
        let g = super::graph_id(&self.store, graph)?;
        self.store
            .transact_to_graph(datums, timestamp, actor, Some("mini-proposal"), g)
    }

    /// Atomically write one or several proposal graphs under one local tx id,
    /// mirroring the bound mini's `transact_graphs`. Every membership check
    /// precedes staging; empty or duplicate parts and a fenced mini refuse.
    pub fn transact_graphs(
        &mut self,
        parts: &[(&str, Vec<crate::store::Datum>)],
        timestamp: &str,
        actor: Option<&str>,
    ) -> Result<i64> {
        if super::super::retire::fenced(&self.store)?.is_some() {
            return Err(Refusal::RetiredFence
                .error("unbound mini write refused (retired-writer-fenced): proposals abandoned"));
        }
        if parts
            .iter()
            .any(|(graph, _)| !self.entry.writable.iter().any(|w| w == graph))
        {
            return Err(Refusal::MembershipMismatch
                .error("the graph is not a writable member of this unbound mini"));
        }
        let mut batches = Vec::with_capacity(parts.len());
        for (graph, datums) in parts {
            batches.push((super::graph_id(&self.store, graph)?, datums.clone()));
        }
        self.store
            .transact_graphs_atomic(&batches, timestamp, actor, Some("mini-proposal"))
    }

    /// Abandon proposals and install the native persistent writer fence.
    pub fn abandon(&self) -> Result<()> {
        super::super::retire::fence_writer(
            &self.store,
            &super::super::retire::Retirement {
                name: self.entry.name.clone(),
                store_id: self.entry.store_id.clone(),
                last_merge: "abandoned".into(),
                fenced_head: self.store.latest_tx_id()?,
            },
        )
    }
}

/// Inspect proposal files in a protected namespace; filesystem paths stay local.
pub fn list(directory: &Path, owner: &str) -> Result<Vec<UnboundEntry>> {
    file::private_confined(directory, "namespace-check")?;
    let mut entries = Vec::new();
    for item in std::fs::read_dir(directory).map_err(|_| invalid())? {
        let path = item.map_err(|_| invalid())?.path();
        if !std::fs::symlink_metadata(&path)
            .map_err(|_| invalid())?
            .is_file()
        {
            continue;
        }
        let Ok(mini) = UnboundMini::inspect(&path) else {
            continue;
        };
        if mini.entry.owner == owner {
            entries.push(mini.entry);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

#[cfg(test)]
#[path = "mini_quipu_unbound_tests.rs"]
mod tests;
