//! Durable graph-local change-feed discontinuities. The file epoch never moves.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Store;
use crate::{Error, Result};

/// The `code` of [`MemberMigrationBoundary::refusal`].
pub const REFUSAL_CODE: &str = "member_migration_boundary";

/// A migration restart point in this file's transaction coordinate space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberMigrationBoundary {
    /// Registered member graph IRI.
    pub graph: String,
    /// First transaction in the crossing, inclusive.
    pub boundary_tx: i64,
    /// Monotonically increasing graph-local migration generation.
    pub member_generation: i64,
    /// Lifecycle reason (for example cutover or reverse).
    pub reason: String,
    /// Last crossing transaction; resume strictly after it following bootstrap.
    pub restart_tx: i64,
}

impl MemberMigrationBoundary {
    /// Stable payload shared by HTTP, SSE and WebSocket refusals.
    pub fn refusal(&self, all_graphs: bool) -> Value {
        json!({
            "code": REFUSAL_CODE,
            "error": "requested change range crosses a member migration boundary; rebootstrap the member graph",
            "graph": self.graph, "boundary_tx": self.boundary_tx,
            "member_generation": self.member_generation, "reason": self.reason,
            "all_graphs": all_graphs,
            "restart": {"graph": self.graph, "since": self.restart_tx,
                        "member_generation": self.member_generation},
        })
    }
}

/// Check a requested interval, before filtering records or advancing scan hints.
/// `graphs = None` means all graphs; an empty slice means no graphs.
pub fn check_boundaries(
    boundaries: &[MemberMigrationBoundary],
    since: i64,
    through: i64,
    graphs: Option<&[&str]>,
) -> Result<()> {
    if let Some(boundary) = boundaries.iter().find(|b| {
        since < b.restart_tx
            && b.boundary_tx <= through
            && graphs.is_none_or(|graphs| graphs.contains(&b.graph.as_str()))
    }) {
        return Err(Error::MemberMigrationBoundary {
            boundary: boundary.clone(),
            all_graphs: graphs.is_none(),
        });
    }
    Ok(())
}

impl Store {
    /// Lifecycle API for forward cutover and reverse reconciliation. Run the
    /// crossing writes and the boundary in one savepoint. The returned restart
    /// coordinate follows every crossing write, including an empty migration.
    /// Caller-owned outer transactions remain authoritative: releasing this
    /// savepoint does not commit them. Callbacks must not commit the outer scope.
    pub fn with_member_migration<T>(
        &mut self,
        graph: &str,
        generation: i64,
        reason: &str,
        at: &str,
        crossing: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, MemberMigrationBoundary)> {
        self.ensure_ownership_writable()?;
        self.conn
            .execute_batch("SAVEPOINT quipu_member_migration")?;
        let result = (|| {
            let start = self.latest_tx_id()? + 1;
            let result = crossing(self)?;
            let boundary =
                self.record_member_migration_boundary(graph, start, generation, reason, at)?;
            Ok((result, boundary))
        })();
        match result {
            Ok(result) => {
                self.conn.execute_batch("RELEASE quipu_member_migration")?;
                Ok(result)
            }
            Err(error) => {
                super::release::rollback_release(&self.conn, "quipu_member_migration")?;
                self.read_model.borrow_mut().clear();
                Err(error)
            }
        }
    }

    /// Record the end of a crossing inside an existing transaction/savepoint.
    /// `boundary_tx` is the first transaction written by that crossing (or
    /// `latest_tx_id() + 1` for a fact-free crossing). Call before committing.
    /// A dedicated transaction marker makes even a fact-free boundary visible.
    /// This API never commits; the caller must commit or roll back both writes.
    pub fn record_member_migration_boundary(
        &self,
        graph: &str,
        boundary_tx: i64,
        generation: i64,
        reason: &str,
        at: &str,
    ) -> Result<MemberMigrationBoundary> {
        self.record_member_boundary_inner((graph, false), boundary_tx, generation, reason, at)
    }

    /// The caller has checked sealed set membership. Preserve the strict public
    /// boundary API while allowing a fenced, proven empty legacy member.
    #[cfg(all(unix, feature = "ownership-witness-s3"))]
    pub(super) fn record_empty_set_boundary(
        &self,
        graph: &str,
        generation: i64,
        at: &str,
    ) -> Result<MemberMigrationBoundary> {
        if !self.routed_graphs_fenced()?.iter().any(|g| g == graph)
            || !self.export_declared_set_member(graph)?.is_empty()
        {
            return Err(Error::InvalidValue(
                "empty set boundary requires a fenced empty member".into(),
            ));
        }
        self.record_member_boundary_inner(
            (graph, true),
            self.latest_tx_id()? + 1,
            generation,
            "set_forward",
            at,
        )
    }

    fn record_member_boundary_inner(
        &self,
        (graph, empty): (&str, bool),
        boundary_tx: i64,
        generation: i64,
        reason: &str,
        at: &str,
    ) -> Result<MemberMigrationBoundary> {
        self.ensure_ownership_writable()?;
        if self.conn.is_autocommit()
            || boundary_tx <= 0
            || boundary_tx > self.latest_tx_id()?.saturating_add(1)
            || generation < 0
            || reason.is_empty()
            || graph == crate::schema::ROOT_GRAPH_IRI
            || graph == "ROOT"
            || (!empty && self.committed_graph_id(graph)?.is_none())
        {
            return Err(Error::InvalidValue(
                "member boundary requires a transaction, registered named graph, generation and reason".into(),
            ));
        }
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS member_migration_boundaries (
                graph_iri TEXT NOT NULL, boundary_tx INTEGER NOT NULL CHECK (boundary_tx > 0),
                member_generation INTEGER NOT NULL, reason TEXT NOT NULL,
                restart_tx INTEGER NOT NULL CHECK (restart_tx >= boundary_tx),
                PRIMARY KEY (graph_iri, member_generation)
            );",
        )?;
        let previous: Option<i64> = self.conn.query_row(
            "SELECT MAX(member_generation) FROM member_migration_boundaries WHERE graph_iri = ?1",
            [graph],
            |r| r.get(0),
        )?;
        if previous.is_some_and(|g| generation <= g) {
            return Err(Error::InvalidValue("member generation must advance".into()));
        }
        self.conn
            .execute("INSERT INTO transactions(timestamp) VALUES (?1)", [at])?;
        let tx = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT INTO member_migration_boundaries VALUES (?1, ?2, ?3, ?4, ?5)",
            params![graph, boundary_tx, generation, reason, tx],
        )?;
        Ok(MemberMigrationBoundary {
            graph: graph.into(),
            boundary_tx,
            member_generation: generation,
            reason: reason.into(),
            restart_tx: tx,
        })
    }

    /// Read-only, including on stores created before boundaries existed.
    pub fn member_migration_boundaries(&self) -> Result<Vec<MemberMigrationBoundary>> {
        if self.conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'member_migration_boundaries'",
            [], |_| Ok(()),
        ).optional()?.is_none() {
            return Ok(Vec::new());
        }
        Ok(self
            .conn
            .prepare(
                "SELECT graph_iri, boundary_tx, member_generation, reason, restart_tx
             FROM member_migration_boundaries ORDER BY boundary_tx DESC, graph_iri",
            )?
            .query_map([], |r| {
                Ok(MemberMigrationBoundary {
                    graph: r.get(0)?,
                    boundary_tx: r.get(1)?,
                    member_generation: r.get(2)?,
                    reason: r.get(3)?,
                    restart_tx: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?)
    }

    /// Validate an inclusive upper transaction bound in the caller's snapshot.
    pub fn check_member_migration_boundary(
        &self,
        since: i64,
        through: i64,
        graphs: Option<&[i64]>,
    ) -> Result<()> {
        let labels = graphs
            .map(|ids| {
                ids.iter()
                    .map(|g| {
                        if *g == 0 {
                            Ok("ROOT".to_string())
                        } else {
                            self.resolve(*g)
                        }
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let refs = labels
            .as_ref()
            .map(|labels| labels.iter().map(String::as_str).collect::<Vec<_>>());
        check_boundaries(
            &self.member_migration_boundaries()?,
            since,
            through,
            refs.as_deref(),
        )
    }
}

#[cfg(test)]
#[path = "member_boundary_tests.rs"]
mod tests;
