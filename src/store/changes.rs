//! Change feed: the fact log served as a consumer contract (quipu-2ae).
//!
//! The append-only `facts` table has been a change stream all along; this
//! module gives it the API contract Spanner's change streams spell out
//! (docs/design/spanner-capabilities.md §4.4), adapted to a pull surface:
//!
//! - **Records** are `(tx, sequence, op, graph, entity, attribute, value)`,
//!   derived from rows — never a second log to drift from the first. A
//!   retract's op=0 row carries the retracted value, so the old value rides
//!   the record without a lookup. Each record also carries the row's valid
//!   time (`valid_from`, `valid_to`): without it a replica can only guess the
//!   commit time, and a fact valid since last year replays as valid since today.
//!   An assert's `valid_to` is the bound it was written with. A later retract
//!   closes the row in place, so a row a later transaction closed reports
//!   `valid_to: null` here and the closing arrives as that retract's record —
//!   otherwise a record would change after the fact and a replica would assert
//!   an already-closed fact that its retract then cannot find.
//! - **Cursor = transaction id, whole transactions only.** A page always ends
//!   on a tx boundary, so every cursor is a consistent prefix of commit
//!   history — a reader never observes half a transaction, which is the same
//!   contract Spanner words as "all transactions with commit ts ≤ T and none
//!   after".
//! - **Ordering**: per entity, records arrive in commit order (tx, then
//!   `rowid` — the write order inside the tx). Across entities there is no
//!   promise, exactly like Spanner's per-key contract.
//! - **Value capture modes** copied outright: `new_values` (a retract record
//!   identifies the fact but omits the value), `old_and_new_values` (a
//!   retract carries the value it ended as `old_value`), `new_row` (each
//!   record also carries the entity's full state as of that tx, so consumers
//!   skip the read-back Spanner's docs call out as the anti-pattern).
//! - **Watermark instead of heartbeat.** A pull surface has no idle stream to
//!   heartbeat on; every page carries `watermark_tx` + `watermark_timestamp`
//!   (the newest committed transaction) so an empty page with an advancing
//!   watermark reads as "idle", and a watermark that never moves reads as
//!   "check the writer" — the idle-vs-broken distinction the heartbeat exists
//!   for.
//! - **The log is permanent.** Unlike Spanner's 1–30 day retention, the fact
//!   log never garbage-collects, so a cursor never expires.

use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value as Json, json};

use crate::error::Result;
use crate::types::Value;

use super::Store;

/// How much value state each change record carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// Asserts carry the value; retract records identify `(entity,
    /// attribute)` but omit the value.
    NewValues,
    /// Retract records also carry the value they ended, as `old_value`.
    OldAndNewValues,
    /// `OldAndNewValues` plus the entity's full state as of the record's
    /// transaction, under `row`.
    NewRow,
}

impl Capture {
    /// Parse the wire name; unknown names are an error, not a default —
    /// a consumer that misspells a capture mode must hear about it.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "new_values" => Some(Self::NewValues),
            "old_and_new_values" => Some(Self::OldAndNewValues),
            "new_row" => Some(Self::NewRow),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::NewValues => "new_values",
            Self::OldAndNewValues => "old_and_new_values",
            Self::NewRow => "new_row",
        }
    }
}

/// One page of the feed. `records` covers whole transactions; pass `next_tx`
/// back as the cursor to page forward (it stays put on an empty page, so
/// polling is a fixpoint).
#[derive(Debug)]
pub struct ChangePage {
    pub records: Vec<Json>,
    /// The cursor this page answers: it covers every transaction in scope in
    /// `(since, next_tx]`. A follower whose cursor is below `since` would skip
    /// transactions by applying it, so it must resume instead.
    pub since: i64,
    pub next_tx: i64,
    pub watermark_tx: i64,
    pub watermark_timestamp: Option<String>,
    pub capture: Capture,
    /// The store these records came from, and its log epoch. A follower that
    /// sees either change is reading a different history (a restore, a clone
    /// or removed records) and must re-bootstrap rather than keep its cursor.
    pub store_id: String,
    pub log_epoch: String,
}

impl ChangePage {
    #[must_use]
    pub fn to_json(&self) -> Json {
        json!({
            "records": self.records,
            "since": self.since,
            "next_tx": self.next_tx,
            "watermark_tx": self.watermark_tx,
            "watermark_timestamp": self.watermark_timestamp,
            "capture": self.capture.as_str(),
            "source": {"store_id": self.store_id, "log_epoch": self.log_epoch},
        })
    }
}

/// The page query: the first `LIMIT ?2` transactions after the cursor `?1`,
/// optionally in graph `?3`.
///
/// `+g` keeps the graph test out of index selection. With no `sqlite_stat1`,
/// a bare `g = ?3` made SQLite pick `idx_geav (g=?)`, read EVERY row of the
/// graph and DISTINCT them in a temp B-tree, whatever the cursor. Measured on a
/// production copy (seeds board graph, 2.1M rows): 0.71-0.79s warm and 15.9s
/// cold for 50 transactions, at any cursor. That one read crossed camayoc
/// ingress's 2.5s guard (aegis-mus). On `idx_tx (tx>?)` the walk follows commit
/// order and stops at the page: <15ms with identical rows.
///
/// The trade: a graph with few rows read from an old cursor now walks every
/// row after the cursor (1.4s warm from cursor 0 on that copy). No production
/// caller reads that way; a `(g, tx)` index is the fix if one appears.
fn page_sql(graph: bool) -> &'static str {
    if graph {
        "SELECT DISTINCT tx FROM facts WHERE tx > ?1 AND +g = ?3 ORDER BY tx LIMIT ?2"
    } else {
        "SELECT DISTINCT tx FROM facts WHERE tx > ?1 ORDER BY tx LIMIT ?2"
    }
}

/// Record filters beyond the graph (aegis-n0wc.3): the predicates and
/// subjects a change subscriber asked for, as term ids. `None` is no filter;
/// `Some(empty)` matches nothing (every requested IRI is unknown to the store).
#[derive(Debug, Default, Clone)]
pub struct TermScope {
    /// Attribute (predicate) term ids.
    pub attributes: Option<Vec<i64>>,
    /// Entity (subject) term ids.
    pub entities: Option<Vec<i64>>,
}

impl TermScope {
    /// Whether this scope filters anything.
    pub fn is_unscoped(&self) -> bool {
        self.attributes.is_none() && self.entities.is_none()
    }

    /// The SQL conjuncts for this scope. `+` keeps them out of index
    /// selection, for the reason [`page_sql`] gives for `+g`.
    fn sql(&self) -> String {
        let mut out = String::new();
        if let Some(a) = &self.attributes {
            out.push_str(&format!(" AND +a IN ({})", id_list(a)));
        }
        if let Some(e) = &self.entities {
            out.push_str(&format!(" AND +e IN ({})", id_list(e)));
        }
        out
    }
}

/// [`page_sql`] with a [`TermScope`]: the transactions after the cursor that
/// wrote a row in scope.
fn scoped_page_sql(graph: bool, scope: &TermScope) -> String {
    format!(
        "SELECT DISTINCT tx FROM facts WHERE tx > ?1{}{} ORDER BY tx LIMIT ?2",
        if graph { " AND +g = ?3" } else { "" },
        scope.sql()
    )
}

/// Graph ids as an SQL list. An empty set matches nothing.
/// JSON's worst case: a control character escapes to six bytes (`\u0000`).
pub const ESCAPE_FACTOR: u64 = 6;
/// A record's keys, numbers and punctuation, beyond its strings.
pub const RECORD_OVERHEAD: u64 = 288;

fn id_list(graphs: &[i64]) -> String {
    if graphs.is_empty() {
        return "NULL".into();
    }
    graphs
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

impl Store {
    /// Run a change-log observation in one SQLite read snapshot. The callback
    /// must only read; an existing caller-owned transaction is preserved.
    pub fn with_change_snapshot<T>(&self, observe: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let snapshot = self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?;
        let result = observe(self)?;
        if let Some(snapshot) = snapshot {
            snapshot.commit()?;
        }
        Ok(result)
    }

    /// Serve change records for transactions STRICTLY AFTER `since_tx`, at
    /// most `max_txs` transactions (whole transactions only). `graph`
    /// restricts to one graph id (`0` = ROOT); `None` spans all graphs, with
    /// each record naming its own.
    pub fn changes_after(
        &self,
        since_tx: i64,
        max_txs: usize,
        capture: Capture,
        graph: Option<i64>,
    ) -> Result<ChangePage> {
        self.changes_after_scoped(since_tx, max_txs, capture, graph, &TermScope::default())
    }

    /// [`Store::changes_after`] narrowed to the predicates and subjects in
    /// `scope` (aegis-n0wc.3): only transactions with a record in scope, each
    /// with only those records, renumbered from 0 as the stream's hub does.
    pub fn changes_after_scoped(
        &self,
        since_tx: i64,
        max_txs: usize,
        capture: Capture,
        graph: Option<i64>,
        scope: &TermScope,
    ) -> Result<ChangePage> {
        self.with_change_snapshot(|store| {
            store.changes_after_scoped_snapshot(since_tx, max_txs, capture, graph, scope)
        })
    }

    fn changes_after_scoped_snapshot(
        &self,
        since_tx: i64,
        max_txs: usize,
        capture: Capture,
        graph: Option<i64>,
        scope: &TermScope,
    ) -> Result<ChangePage> {
        // The page's transactions: those that wrote a row in scope. Retracts
        // insert an op=0 row at their own tx, so `tx > since` alone sees them.
        let (watermark_tx, watermark_timestamp) = self.latest_transaction()?;
        let sql = if scope.is_unscoped() {
            page_sql(graph.is_some()).to_string()
        } else {
            scoped_page_sql(graph.is_some(), scope)
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let tx_ids: Vec<i64> = match graph {
            Some(g) => stmt
                .query_map(params![since_tx, max_txs as i64, g], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?,
            None => stmt
                .query_map(params![since_tx, max_txs as i64], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?,
        };

        let through = if graph.is_some() || tx_ids.len() < max_txs {
            watermark_tx
        } else {
            tx_ids.last().copied().unwrap_or(since_tx)
        };
        self.check_member_migration_boundary(
            since_tx,
            through,
            graph.as_ref().map(std::slice::from_ref),
        )?;
        let mut records = Vec::new();
        for tx in &tx_ids {
            self.records_for_tx(
                *tx,
                capture,
                graph.as_ref().map(std::slice::from_ref),
                scope,
                &mut records,
            )?;
        }
        Ok(ChangePage {
            records,
            since: since_tx,
            next_tx: tx_ids.last().copied().unwrap_or(since_tx),
            watermark_tx,
            watermark_timestamp,
            capture,
            store_id: self.store_id()?,
            log_epoch: self.log_epoch()?,
        })
    }

    /// [`Store::changes_after`] for a SET of graphs (ids, `0` = ROOT): the
    /// first `max_txs` transactions after `since_tx` that wrote any of them,
    /// each with only its records in those graphs. The replication stream's
    /// read (`replicate_source`); the caller holds one read transaction
    /// around it so the page and its watermark are one snapshot.
    pub fn changes_in_graphs(
        &self,
        since_tx: i64,
        max_txs: usize,
        capture: Capture,
        graphs: &[i64],
    ) -> Result<ChangePage> {
        self.with_change_snapshot(|store| {
            store.changes_in_graphs_snapshot(since_tx, max_txs, capture, graphs)
        })
    }

    fn changes_in_graphs_snapshot(
        &self,
        since_tx: i64,
        max_txs: usize,
        capture: Capture,
        graphs: &[i64],
    ) -> Result<ChangePage> {
        let (watermark_tx, watermark_timestamp) = self.latest_transaction()?;
        self.check_member_migration_boundary(since_tx, watermark_tx, Some(graphs))?;
        // Graph ids are integers, so they are written into the SQL directly.
        // `+g` keeps the graph test out of index selection (see `page_sql`).
        let sql = format!(
            "SELECT DISTINCT tx FROM facts WHERE tx > ?1 AND +g IN ({}) ORDER BY tx LIMIT ?2",
            id_list(graphs)
        );
        let tx_ids: Vec<i64> = self
            .conn
            .prepare(&sql)?
            .query_map(params![since_tx, max_txs as i64], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut records = Vec::new();
        for tx in &tx_ids {
            self.records_for_tx(
                *tx,
                capture,
                Some(graphs),
                &TermScope::default(),
                &mut records,
            )?;
        }
        Ok(ChangePage {
            records,
            since: since_tx,
            next_tx: tx_ids.last().copied().unwrap_or(since_tx),
            watermark_tx,
            watermark_timestamp,
            capture,
            store_id: self.store_id()?,
            log_epoch: self.log_epoch()?,
        })
    }

    /// The bounded pre-pass for [`Store::changes_in_graphs`]: the first
    /// `max_txs` transactions after `since_tx` that wrote any of `graphs`, each
    /// with its in-scope row count. Counted in SQL, so no record is built.
    pub fn tx_rows_in_graphs(
        &self,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
    ) -> Result<Vec<(i64, u64)>> {
        self.tx_rows_through(since_tx, max_txs, graphs, self.latest_tx_id()?)
    }

    pub(crate) fn tx_rows_through(
        &self,
        since_tx: i64,
        max_txs: usize,
        graphs: &[i64],
        head: i64,
    ) -> Result<Vec<(i64, u64)>> {
        self.check_member_migration_boundary(since_tx, head, Some(graphs))?;
        let sql = format!(
            "SELECT tx, COUNT(*) FROM facts WHERE tx > ?1 AND tx <= ?3 AND +g IN ({}) \
             GROUP BY tx ORDER BY tx LIMIT ?2",
            id_list(graphs)
        );
        let rows = self
            .conn
            .prepare(&sql)?
            .query_map(params![since_tx, max_txs as i64, head], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// An upper bound on the encoded bytes of `tx`'s records in `graphs`, as
    /// [`Store::changes_in_graphs`] would build them, read without building
    /// them: string lengths come from SQL `length()` over each string cast to a
    /// blob, so no IRI, value or metadata is loaded. (On text, `length()` counts
    /// characters only up to the first NUL; on a blob it counts every byte.) Every string counts at JSON's worst-case escaping
    /// ([`ESCAPE_FACTOR`] bytes per byte), the transaction's timestamp, actor
    /// and source count once per record (each record repeats them), and a
    /// record adds [`RECORD_OVERHEAD`] for its keys and numbers. Counting stops
    /// once the bound passes `cap`, so a refusal reads at most what it refuses.
    pub fn tx_encoded_bound(&self, tx: i64, graphs: &[i64], cap: u64) -> Result<u64> {
        let meta: u64 = self
            .conn
            .query_row(
                "SELECT length(CAST(timestamp AS BLOB)) + COALESCE(length(CAST(actor AS BLOB)), 0) \
                 + COALESCE(length(CAST(source AS BLOB)), 0) FROM transactions WHERE id = ?1",
                params![tx],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or(0)
            .unsigned_abs();
        // A Ref is tag 0 plus an 8-byte id; only those blobs are read whole.
        let sql = format!(
            "SELECT e, a, g, length(v), CASE WHEN substr(v, 1, 1) = x'00' THEN v END, \
                    length(CAST(valid_from AS BLOB)) + COALESCE(length(CAST(valid_to AS BLOB)), 0) + \
                    COALESCE((SELECT MAX(length(CAST(c.valid_to AS BLOB))) FROM facts c \
                      WHERE facts.op=0 AND c.op=1 AND c.retracted_tx=facts.tx \
                      AND c.e=facts.e AND c.a=facts.a AND c.v=facts.v AND c.g=facts.g), 0) \
             FROM facts WHERE tx = ?1 AND g IN ({})",
            id_list(graphs)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![tx])?;
        let mut lengths: HashMap<i64, u64> = HashMap::new();
        let mut total = 0u64;
        while let Some(r) = rows.next()? {
            let (e, a, g): (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
            let value_len = r.get::<_, i64>(3)?.unsigned_abs();
            let reference =
                r.get::<_, Option<Vec<u8>>>(4)?
                    .and_then(|v| match Value::from_bytes(&v) {
                        Ok(Value::Ref(id)) => Some(id),
                        _ => None,
                    });
            let times = r.get::<_, Option<i64>>(5)?.unwrap_or(0).unsigned_abs();
            let mut strings = meta + times + self.term_len(e, &mut lengths)?;
            strings += self.term_len(a, &mut lengths)?;
            strings += if g == 0 {
                4
            } else {
                self.term_len(g, &mut lengths)?
            };
            strings += match reference {
                Some(id) => self.term_len(id, &mut lengths)?,
                None => value_len,
            };
            total = total.saturating_add(strings * ESCAPE_FACTOR + RECORD_OVERHEAD);
            if total > cap {
                break;
            }
        }
        Ok(total)
    }

    /// A term's IRI length in bytes, from SQL `length()` on the IRI cast to a
    /// blob, so the IRI is never loaded.
    fn term_len(&self, id: i64, seen: &mut HashMap<i64, u64>) -> Result<u64> {
        if let Some(len) = seen.get(&id) {
            return Ok(*len);
        }
        let local: Option<i64> = self
            .conn
            .query_row(
                "SELECT length(CAST(iri AS BLOB)) FROM main.terms WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        // An attached layer's term is resolved the ordinary way.
        let len = match local {
            Some(len) => len.unsigned_abs(),
            None => self.resolve(id)?.len() as u64,
        };
        seen.insert(id, len);
        Ok(len)
    }

    fn latest_transaction(&self) -> Result<(i64, Option<String>)> {
        let row = self
            .conn
            .query_row(
                "SELECT id, timestamp FROM transactions ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .or_else(|_| Ok::<_, rusqlite::Error>((0, None)))?;
        Ok(row)
    }

    pub(crate) fn records_for_tx(
        &self,
        tx: i64,
        capture: Capture,
        graphs: Option<&[i64]>,
        scope: &TermScope,
        out: &mut Vec<Json>,
    ) -> Result<()> {
        let (timestamp, actor, source) = self
            .conn
            .query_row(
                "SELECT timestamp, actor, source FROM transactions WHERE id = ?1",
                params![tx],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .unwrap_or((None, None, None));

        let mut sql = String::from(
            "SELECT e, a, v, g, op, valid_from, \
                          CASE WHEN retracted_tx IS NULL THEN valid_to END \
                          FROM facts WHERE tx = ?1",
        );
        if let Some(graphs) = graphs {
            sql.push_str(&format!(" AND g IN ({})", id_list(graphs)));
        }
        sql.push_str(&scope.sql());
        // rowid is the write order inside the transaction — the per-entity
        // ordering promise rides on it.
        sql.push_str(" ORDER BY rowid");
        let mut stmt = self.conn.prepare(&sql)?;
        type Row = (i64, i64, Vec<u8>, i64, i32, String, Option<String>);
        let rows: Vec<Row> = {
            let map = |r: &rusqlite::Row<'_>| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            };
            stmt.query_map(params![tx], map)?
                .collect::<std::result::Result<_, _>>()?
        };

        for (sequence, (e, a, v, g, op, valid_from, valid_to)) in rows.into_iter().enumerate() {
            let value = Value::from_bytes(&v)?;
            let op_name = match op {
                0 => "retract",
                2 => "tombstone",
                _ => "assert",
            };
            let mut record = json!({
                "tx": tx,
                "sequence": sequence,
                "timestamp": timestamp,
                "actor": actor,
                "source": source,
                "op": op_name,
                "graph": if g == 0 { "ROOT".to_string() } else { self.resolve(g)? },
                "entity": self.resolve(e)?,
                "attribute": self.resolve(a)?,
                "valid_from": valid_from,
                "valid_to": valid_to,
            });
            if op == 0 {
                record["retracted_valid_at"] = json!(self.retracted_valid_at(tx, e, a, &v, g)?);
            }
            match (op_name, capture) {
                // A retract under new_values identifies the fact but not the
                // value it ended — the mode exists for consumers that only
                // mirror current state.
                ("retract", Capture::NewValues) => {}
                ("retract", _) => {
                    record["old_value"] = self.value_json(&value)?;
                }
                _ => {
                    record["value"] = self.value_json(&value)?;
                }
            }
            if capture == Capture::NewRow {
                record["row"] = self.row_as_of(e, g, tx)?;
            }
            out.push(record);
        }
        Ok(())
    }

    /// Recover the actual close, including historical fork promotions whose
    /// audit row did not carry it. Never substitute the commit timestamp.
    fn retracted_valid_at(&self, tx: i64, e: i64, a: i64, v: &[u8], g: i64) -> Result<String> {
        let (close, count): (Option<String>, i64) = self.conn.query_row(
            "SELECT MIN(valid_to), COUNT(DISTINCT valid_to) + (COUNT(*) != COUNT(valid_to)) FROM facts \
             WHERE op=1 AND retracted_tx=?1 AND e=?2 AND a=?3 AND v=?4 AND g=?5",
            params![tx, e, a, v, g],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        match (close, count) {
            (Some(close), 1) => Ok(close),
            _ => Err(crate::Error::InvalidValue(format!(
                "retraction in tx {tx} has no unambiguous valid-time close"
            ))),
        }
    }

    /// The entity's full state in `graph` as of transaction `tx` — the same
    /// as-of predicate the fork snapshot uses, so the two surfaces cannot
    /// disagree about what "live at tx N" means.
    fn row_as_of(&self, entity: i64, graph: i64, tx: i64) -> Result<Json> {
        let mut stmt = self.conn.prepare(
            "SELECT a, v FROM facts \
             WHERE e = ?1 AND g = ?2 AND op = 1 AND tx <= ?3 \
               AND (valid_to IS NULL OR retracted_tx > ?3) \
             ORDER BY a, rowid",
        )?;
        let rows: Vec<(i64, Vec<u8>)> = stmt
            .query_map(params![entity, graph, tx], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut row = serde_json::Map::new();
        for (a, v) in rows {
            let attr = self.resolve(a)?;
            let value = self.value_json(&Value::from_bytes(&v)?)?;
            match row.get_mut(&attr) {
                Some(Json::Array(list)) => list.push(value),
                Some(existing) => {
                    let first = existing.take();
                    *existing = json!([first, value]);
                }
                None => {
                    row.insert(attr, value);
                }
            }
        }
        Ok(Json::Object(row))
    }

    /// JSON for a stored value. Refs resolve to their IRI under `"ref"` so a
    /// consumer can tell an edge from a string that happens to look like one.
    pub(crate) fn value_json(&self, value: &Value) -> Result<Json> {
        Ok(match value {
            Value::Ref(id) => json!({"ref": self.resolve(*id)?}),
            Value::Str(s) => json!(s),
            Value::Int(i) => json!(i),
            Value::Float(f) => json!(f),
            Value::Bool(b) => json!(b),
            // The body rides along so a replica built from the feed can hold
            // the value; a length alone replays as a different fact.
            Value::Triple(t) => json!({"triple":t}),
            Value::Bytes(b) => json!({"bytes_len": b.len(), "base64": STANDARD.encode(b)}),
            Value::Lang { lexical, lang } => json!({"value": lexical, "lang": lang}),
            Value::Typed { lexical, datatype } => json!({"value": lexical, "datatype": datatype}),
        })
    }
}

/// Membership (`member`) conditions for change-stream filters (aegis-n0wc.3).
#[path = "changes_member.rs"]
pub mod member;

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "changes_replay_tests.rs"]
mod replay_tests;

#[cfg(test)]
#[path = "changes_asof_tests.rs"]
mod asof_tests;

#[cfg(test)]
#[path = "changes_bound_tests.rs"]
mod bound_tests;
