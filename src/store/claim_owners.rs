//! Co-owners of a value that is already current (`claim_owners` in `schema.rs`).
//!
//! Identical facts asserted by different sources keep independent ownership:
//! a value stays visible until its last owner retracts it. Before this table,
//! each new owner was another current `facts` row, so a producer that re-sends
//! an unchanged node in every episode added one current row per value per
//! delivery, and every reader of that entity's current claims paid for all of
//! them. An episode re-assertion of an unchanged current value is now recorded
//! here instead. Ownership, retraction and audit keep the same meaning:
//!
//! - a co-owner is found by the same source-scoped readers as a row owner;
//! - retracting a co-owner closes only its row here;
//! - retracting the row owner while co-owners remain promotes the earliest
//!   co-owner into `facts` under its own transaction and `valid_from`, so the
//!   value stays current, as it did when the co-owner held its own row.
//!
//! A promoted co-owner's row carries an OLD transaction, which followers have
//! already read. Its `claim_owners` row therefore stays, closed by the
//! promoting transaction (`retracted_tx`, with no `valid_to`), and the change
//! feed uses it to keep that old transaction as it was served and to report
//! the takeover in the transaction that caused it (`changes_carry.rs`).
//!
//! A co-owner is live while open and backed by an EARLIER current `facts` row
//! for the same `(e, a, v, g)`. Any path that closes every current row (an
//! unscoped retraction, a functional supersede) therefore ends co-ownership
//! without having to know about this table, and a later re-assertion, whose
//! transaction is newer, never revives a stale co-owner.
use super::source_claims::ClaimWindow;
use super::{Datum, Store};
use crate::{Fact, Result};
use rusqlite::{OptionalExtension, params};

/// Only episode sources are recorded as co-owners. Every delivery of an
/// episode producer is a new `episode:<name>` source, so the same-source
/// idempotency never applies to it. Snapshot producers use one stable source
/// and are already idempotent; reasoner, OWL and mapping sources keep their
/// rows, so their own source-scoped readers need no change.
const CO_OWNER_SOURCE_PREFIX: &str = "episode:";

#[cfg(test)]
thread_local! {
    /// Test-only: write every owner as its own `facts` row, the former layout,
    /// so a differential test can run the same writes both ways.
    pub(crate) static LEGACY_ROWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Live predicate for a co-owner row aliased `alias`.
pub(crate) fn live(alias: &str) -> String {
    format!(
        "{alias}.retracted_tx IS NULL AND EXISTS (SELECT 1 FROM facts p \
         WHERE p.g = {alias}.g AND p.e = {alias}.e AND p.a = {alias}.a AND p.v = {alias}.v \
         AND p.op = 1 AND p.valid_to IS NULL AND p.tx < {alias}.tx)"
    )
}

/// Live co-owner rows of one source in one graph, shaped like `collect_facts`.
fn source_sql(graph_filter: bool) -> String {
    let graph = if graph_filter { "AND c.g = ?2" } else { "" };
    format!(
        "SELECT c.e, c.a, c.v, c.tx, c.valid_from, NULL, 1 \
         FROM claim_owners c JOIN transactions t ON c.tx = t.id \
         WHERE t.source = ?1 {graph} AND {} ORDER BY c.e, c.a, c.v",
        live("c")
    )
}

/// Does source `?5` hold a live co-owner claim on `(?1, ?2, ?3, ?4)`?
///
/// CROSS JOIN fixes the order: seek the source's few transactions, then each
/// exact key. Driven from the value instead, a node re-sent by 100k
/// deliveries would scan every co-owner on each re-assertion.
pub(super) fn source_co_owner_sql() -> String {
    format!(
        "SELECT 1 FROM transactions t CROSS JOIN claim_owners c \
         WHERE t.source IS ?5 AND c.e=?1 AND c.a=?2 AND c.v=?3 AND c.g=?4 AND c.tx=t.id \
         AND {} LIMIT 1",
        live("c")
    )
}

/// The earliest live co-owner left after a scoped close, promoted if the
/// value would otherwise disappear.
pub(super) struct Heir {
    e: i64,
    a: i64,
    v: Vec<u8>,
    g: i64,
    pub(super) tx: i64,
    valid_from: String,
}

/// `later` starts no earlier than `earlier`. Unparseable times only compare
/// equal, so an uncertain case keeps its own `facts` row.
pub(super) fn starts_no_earlier(earlier: &str, later: &str) -> bool {
    use crate::time::epoch_of_rfc3339 as secs;
    match (secs(earlier), secs(later)) {
        // Within one second the epoch drops fractions, so fall back to the
        // spelling, which keeps an uncertain case on its own row.
        (Some(a), Some(b)) => a < b || (a == b && earlier <= later),
        _ => earlier == later,
    }
}

impl Store {
    /// Whether this store has the table (a read-only open of an older file
    /// runs no DDL).
    pub(crate) fn has_claim_owners(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='claim_owners')",
            [],
            |r| r.get(0),
        )?)
    }

    /// Record `datum` as a co-owner of its current row. Returns `false` when
    /// it must be written as its own `facts` row instead: a non-episode
    /// source, bounded validity, or a validity that starts before the current
    /// row's (dropping that row would change valid-time reads).
    pub(super) fn record_co_owner(
        &self,
        datum: &Datum,
        graph: i64,
        tx: i64,
        source: Option<&str>,
    ) -> Result<bool> {
        #[cfg(test)]
        if LEGACY_ROWS.with(std::cell::Cell::get) {
            return Ok(false);
        }
        if datum.valid_to.is_some()
            || !source.is_some_and(|s| s.starts_with(CO_OWNER_SOURCE_PREFIX))
        {
            return Ok(false);
        }
        let mut current = self.prepare_cached(
            "SELECT v, valid_from FROM facts WHERE g=?4 AND e=?1 AND a=?2 AND v=?3 \
             AND op=1 AND valid_to IS NULL ORDER BY tx LIMIT 1",
        )?;
        for bytes in self.literal_aliases(&datum.value, false)? {
            let row = current
                .query_row(params![datum.entity, datum.attribute, bytes, graph], |r| {
                    Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?;
            let Some((v, from)) = row else { continue };
            if !starts_no_earlier(&from, &datum.valid_from) {
                return Ok(false);
            }
            // This transaction may already hold the record of a claim it ended.
            // A promotion would need that same slot once the record is served,
            // so the claim takes it now (`changes_carry.rs` derives the end).
            if self
                .prepare_cached("SELECT 1 FROM facts WHERE e=?1 AND a=?2 AND v=?3 AND tx=?4")?
                .exists(params![datum.entity, datum.attribute, v, tx])?
            {
                return Ok(false);
            }
            self.prepare_cached(
                "INSERT INTO claim_owners(e,a,v,g,tx,valid_from) VALUES(?1,?2,?3,?4,?5,?6) \
                 ON CONFLICT DO NOTHING",
            )?
            .execute(params![
                datum.entity,
                datum.attribute,
                v,
                graph,
                tx,
                datum.valid_from
            ])?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Does `source` hold a live co-owner claim on these exact bytes?
    pub(super) fn source_has_co_owner(
        &self,
        e: i64,
        a: i64,
        bytes: &[u8],
        graph: i64,
        source: Option<&str>,
    ) -> Result<bool> {
        let sql = source_co_owner_sql();
        Ok(self
            .prepare_cached(&sql)?
            .exists(params![e, a, bytes, graph, source])?)
    }

    /// Close the co-owner claims a retraction selects, before its `facts`
    /// rows close, and return the co-owner that inherits the value if those
    /// rows leave it without a current row. With no source or window the
    /// retraction is unscoped and closes every co-owner.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn close_co_owners(
        &self,
        e: i64,
        a: i64,
        bytes: &[u8],
        graph: i64,
        tx: i64,
        valid_to: &str,
        retract_source: Option<&str>,
        window: Option<ClaimWindow>,
    ) -> Result<Option<Heir>> {
        let sql = format!(
            "UPDATE claim_owners AS c SET retracted_tx=?5, valid_to=?6 \
             WHERE c.e=?1 AND c.a=?2 AND c.v=?3 AND c.g=?4 AND {} \
             AND (?7 IS NULL OR c.tx IN (SELECT id FROM transactions WHERE source=?7)) \
             AND (?8 IS NULL OR (c.tx>?8 AND c.tx<=?9))",
            live("c")
        );
        self.prepare_cached(&sql)?.execute(params![
            e,
            a,
            bytes,
            graph,
            tx,
            valid_to,
            retract_source,
            window.map(|w| w.after),
            window.map(|w| w.through)
        ])?;
        let heir = format!(
            "SELECT c.tx, c.valid_from FROM claim_owners c \
             WHERE c.e=?1 AND c.a=?2 AND c.v=?3 AND c.g=?4 AND {} ORDER BY c.tx LIMIT 1",
            live("c")
        );
        Ok(self
            .prepare_cached(&heir)?
            .query_row(params![e, a, bytes, graph], |r| {
                Ok(Heir {
                    e,
                    a,
                    v: bytes.to_vec(),
                    g: graph,
                    tx: r.get(0)?,
                    valid_from: r.get(1)?,
                })
            })
            .optional()?)
    }

    /// Give a co-owner recorded earlier in the still open transaction `tx` its
    /// own `facts` row, because `tx` has now ended another claim on the value
    /// and the record of that needs the same slot. Returns whether it did.
    pub(super) fn claim_own_slot(
        &self,
        e: i64,
        a: i64,
        bytes: &[u8],
        graph: i64,
        tx: i64,
    ) -> Result<bool> {
        let slot = params![e, a, bytes, graph, tx];
        let moved = self
            .prepare_cached(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op) \
                 SELECT e,a,v,g,tx,valid_from,1 FROM claim_owners \
                 WHERE e=?1 AND a=?2 AND v=?3 AND g=?4 AND tx=?5 AND retracted_tx IS NULL",
            )?
            .execute(slot)?;
        if moved > 0 {
            self.prepare_cached(
                "DELETE FROM claim_owners WHERE e=?1 AND a=?2 AND v=?3 AND g=?4 AND tx=?5",
            )?
            .execute(slot)?;
        }
        Ok(moved > 0)
    }

    /// Move `heir` into `facts` when transaction `by` left no current row
    /// earlier than it. A LATER current row does not keep it: a co-owner lives
    /// by an earlier row, so it would lapse and its value would vanish with
    /// that row's owner. Every other live co-owner has a later transaction
    /// than the heir, so it stays live.
    ///
    /// Never replaces a row: one in the heir's slot has been served. This
    /// version writes none there, but an older one could, and then the
    /// retraction is refused.
    pub(super) fn promote_heir(&self, heir: &Heir, by: i64) -> Result<()> {
        let backed: bool = self
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM facts WHERE g=?4 AND e=?1 AND a=?2 AND v=?3 \
             AND op=1 AND valid_to IS NULL AND tx<?5)",
            )?
            .query_row(params![heir.e, heir.a, heir.v, heir.g, heir.tx], |r| {
                r.get(0)
            })?;
        if backed {
            return Ok(());
        }
        let promoted = self
            .prepare_cached(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op) \
                 VALUES(?1,?2,?3,?4,?5,?6,NULL,1) ON CONFLICT(e,a,v,tx) DO NOTHING",
            )?
            .execute(params![
                heir.e,
                heir.a,
                heir.v,
                heir.g,
                heir.tx,
                heir.valid_from
            ])?;
        if promoted == 0 {
            return Err(crate::Error::InvalidValue(format!(
                "claim takeover refused: the next owner of {} {} claimed the value in tx {}, \
                 which also records a retraction of it; promoting that claim would change a \
                 served transaction. Retract that owner's claim first, and assert it again \
                 afterwards if it still holds",
                self.resolve(heir.e)?,
                self.resolve(heir.a)?,
                heir.tx
            )));
        }
        self.prepare_cached(
            "UPDATE claim_owners SET retracted_tx=?6 \
             WHERE e=?1 AND a=?2 AND v=?3 AND g=?4 AND tx=?5",
        )?
        .execute(params![heir.e, heir.a, heir.v, heir.g, heir.tx, by])?;
        Ok(())
    }

    /// Does a live co-owner in `graph` outside `source_tag` (and outside the
    /// code producer family `code_producer`) claim a value on `entity`, as its
    /// subject (`as_object == false`) or as its object?
    pub(crate) fn co_owned_reference_outside(
        &self,
        entity: i64,
        as_object: bool,
        source_tag: &str,
        code_producer: Option<&str>,
        graph: i64,
    ) -> Result<bool> {
        if !self.has_claim_owners()? {
            return Ok(false);
        }
        let (column, key) = if as_object {
            ("c.v", crate::Value::Ref(entity).to_bytes().into())
        } else {
            ("c.e", rusqlite::types::Value::Integer(entity))
        };
        let sql = format!(
            "SELECT 1 FROM claim_owners c JOIN transactions t ON t.id = c.tx \
             WHERE c.g = ?4 AND {column} = ?1 AND t.source <> ?2 \
               AND (?3 IS NULL OR (t.source <> ?3 \
                 AND substr(t.source, 1, length(?3) + 1) <> ?3 || ':')) AND {} LIMIT 1",
            live("c")
        );
        Ok(self.conn.prepare_cached(&sql)?.exists(params![
            key,
            source_tag,
            code_producer,
            graph
        ])?)
    }

    /// Does a live co-owner in `graph` outside `source_tag` claim `predicate`
    /// on `entity` (any predicate when `None`)?
    pub(crate) fn co_owned_outside(
        &self,
        entity: i64,
        predicate: Option<i64>,
        source_tag: &str,
        code_producer: Option<&str>,
        graph: i64,
    ) -> Result<bool> {
        let Some(predicate) = predicate else {
            return self.co_owned_reference_outside(
                entity,
                false,
                source_tag,
                code_producer,
                graph,
            );
        };
        if !self.has_claim_owners()? {
            return Ok(false);
        }
        let sql = format!(
            "SELECT 1 FROM claim_owners c JOIN transactions t ON t.id = c.tx \
             WHERE c.g = ?4 AND c.e = ?1 AND c.a = ?2 AND t.source <> ?3 AND {} LIMIT 1",
            live("c")
        );
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .exists(params![entity, predicate, source_tag, graph])?)
    }

    /// Does a live co-owner keep these exact bytes visible after a retraction
    /// scoped to `scope` (and `window`)?
    #[cfg(feature = "shacl")]
    pub(super) fn co_owned_outside_scope(
        &self,
        e: i64,
        a: i64,
        bytes: &[u8],
        graph: i64,
        scope: &str,
        window: Option<ClaimWindow>,
    ) -> Result<bool> {
        if !self.has_claim_owners()? {
            return Ok(false);
        }
        let sql = format!(
            "SELECT 1 FROM claim_owners c JOIN transactions t ON t.id = c.tx \
             WHERE c.e = ?1 AND c.a = ?2 AND c.v = ?3 AND c.g = ?4 \
               AND (t.source <> ?5 OR (?6 IS NOT NULL AND (c.tx <= ?6 OR c.tx > ?7))) \
               AND {} LIMIT 1",
            live("c")
        );
        Ok(self.conn.prepare_cached(&sql)?.exists(params![
            e,
            a,
            bytes,
            graph,
            scope,
            window.map(|w| w.after),
            window.map(|w| w.through)
        ])?)
    }

    /// Transactions and validity starts of the live co-owners of a current
    /// value, oldest first.
    pub(crate) fn live_co_owners(
        &self,
        e: i64,
        a: i64,
        value: &crate::Value,
        graph: i64,
    ) -> Result<Vec<(i64, String)>> {
        if !self.has_claim_owners()? {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT c.tx, c.valid_from FROM claim_owners c \
             WHERE c.e=?1 AND c.a=?2 AND c.v=?3 AND c.g=?4 AND {} ORDER BY c.tx",
            live("c")
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut owners = Vec::new();
        for bytes in self.literal_aliases(value, false)? {
            let rows =
                stmt.query_map(params![e, a, bytes, graph], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in rows {
                owners.push(row?);
            }
        }
        Ok(owners)
    }

    /// Turn `graph`'s co-owner claims back into ordinary `facts` rows, the
    /// shape every copy and archive format already carries. Freeze relocates
    /// a graph's rows into a pack; doing this first keeps its ownership and
    /// audit in the pack instead of stranding them here. The co-owner rows
    /// stay, live ones closed as promoted, until the freeze deletes the graph's
    /// rows: a freeze that fails in between leaves the served history as it was.
    pub(super) fn materialize_claim_owners(&self, graph: i64) -> Result<usize> {
        if !self.has_claim_owners()? {
            return Ok(0);
        }
        self.conn.execute_batch("SAVEPOINT quipu_claim_owners")?;
        let result = (|| -> Result<usize> {
            let sql = format!(
                "INSERT OR IGNORE INTO facts(e,a,v,g,tx,valid_from,valid_to,op,retracted_tx) \
                 SELECT c.e, c.a, c.v, c.g, c.tx, c.valid_from, c.valid_to, 1, c.retracted_tx \
                 FROM claim_owners c WHERE c.g = ?1 AND (c.retracted_tx IS NOT NULL OR {})",
                live("c")
            );
            let moved = self.conn.execute(&sql, [graph])?;
            self.conn.execute(
                &format!(
                    "UPDATE claim_owners AS c SET retracted_tx = \
                     (SELECT MAX(id) + 1 FROM transactions) WHERE c.g = ?1 AND {}",
                    live("c")
                ),
                [graph],
            )?;
            Ok(moved)
        })();
        let finished = match &result {
            Ok(_) => super::release::settle(
                &self.conn,
                self.conn.execute_batch("RELEASE quipu_claim_owners"),
            ),
            Err(_) => super::release::rollback_release(&self.conn, "quipu_claim_owners"),
        };
        let moved = result?;
        finished?;
        Ok(moved)
    }

    /// Drop `graph`'s co-owner rows with the `facts` rows a freeze removes.
    pub(super) fn drop_claim_owners(&self, graph: i64) -> Result<()> {
        if self.has_claim_owners()? {
            self.conn
                .execute("DELETE FROM claim_owners WHERE g = ?1", [graph])?;
        }
        Ok(())
    }

    /// Graphs in which `source` holds a live co-owner claim.
    pub(crate) fn co_owned_graphs(&self, source: &str) -> Result<Vec<i64>> {
        if !self.has_claim_owners()? {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT DISTINCT c.g FROM claim_owners c JOIN transactions t ON c.tx = t.id \
             WHERE t.source = ?1 AND {}",
            live("c")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let graphs = stmt
            .query_map(params![source], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(graphs)
    }

    /// Live co-owner claims of `source`, in `graph` or in every graph.
    pub(crate) fn co_owned_facts(&self, source: &str, graph: Option<i64>) -> Result<Vec<Fact>> {
        if !self.has_claim_owners()? {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(&source_sql(graph.is_some()))?;
        match graph {
            Some(g) => Self::collect_facts(&mut stmt, params![source, g]),
            None => Self::collect_facts(&mut stmt, params![source]),
        }
    }
}

#[cfg(test)]
#[path = "claim_owners_tests.rs"]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "claim_owners_follow_tests.rs"]
mod follow_tests;
