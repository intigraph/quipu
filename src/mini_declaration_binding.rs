//! Write-time declaration bindings in the mini's existing lifecycle/tx records.
//! These detect declaration edits, not an adversary rewriting the entire file
//! and its bindings. Digests are integrity evidence, not authenticated identity.
use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::store::graph_owner::mini_fork::merge::MergeRefusal;
use crate::{Result, mini_quipu_refusal::Refusal};

fn missing() -> crate::Error {
    Refusal::Merge(MergeRefusal::DeclarationBindingMissing).error(
        "mini declaration bindings are missing or unsupported; re-fork from home; nothing was written",
    )
}

fn mismatch() -> crate::Error {
    Refusal::Merge(MergeRefusal::DeclarationBindingMismatch)
        .error("mini declarations differ from their write-time bindings; nothing was written")
}

fn is_mini(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master \
         WHERE type='table' AND name='mini_quipu_identity')",
        [],
        |r| r.get(0),
    )?)
}

fn supported(conn: &Connection) -> Result<()> {
    let version: Option<i64> = conn
        .query_row(
            "SELECT declaration_binding_version FROM main.mini_quipu_identity WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| missing())?;
    if version != Some(1) {
        return Err(missing());
    }
    conn.prepare("SELECT mini_declarations_digest FROM main.transactions LIMIT 0")
        .map_err(|_| missing())?;
    Ok(())
}

fn digest(tx: i64, text: Option<&str>) -> Result<String> {
    let declarations: Option<BTreeMap<String, String>> = text
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| mismatch())?;
    // Sorted map keys and explicit null distinguish no row from an empty map.
    let bytes = serde_json::to_vec(&("quipu-mini-declarations/v1", tx, declarations))
        .map_err(|e| crate::Error::Serialization(e.to_string()))?;
    Ok(crate::share::sha256(&bytes))
}

fn bind(conn: &Connection, tx: i64) -> Result<()> {
    let text: Option<String> = conn
        .query_row(
            "SELECT declarations FROM main.transaction_declarations WHERE tx=?1",
            [tx],
            |r| r.get(0),
        )
        .optional()?;
    let changed = conn.execute(
        "UPDATE main.transactions SET mini_declarations_digest=?1 \
         WHERE id=?2 AND mini_declarations_digest IS NULL",
        params![digest(tx, text.as_deref())?, tx],
    )?;
    if changed != 1 {
        return Err(mismatch());
    }
    Ok(())
}

/// Fresh materialization only. Never backfill an existing mini's history.
pub(crate) fn initialize(conn: &Connection) -> Result<()> {
    conn.execute_batch("ALTER TABLE transactions ADD COLUMN mini_declarations_digest TEXT")?;
    let txs = conn
        .prepare("SELECT id FROM transactions ORDER BY id")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for tx in txs {
        bind(conn, tx)?;
    }
    Ok(())
}

/// Runs inside the same savepoint as declaration insertion on every write path.
pub(crate) fn record(conn: &Connection, tx: i64) -> Result<()> {
    if is_mini(conn)? {
        supported(conn)?;
        bind(conn, tx)?;
    }
    Ok(())
}

/// Admission only: verify the complete set, including absent and orphan rows.
pub(crate) fn verify(conn: &Connection) -> Result<()> {
    supported(conn)?;
    let mut statement = conn
        .prepare(
            "SELECT t.id, t.mini_declarations_digest, d.declarations \
         FROM main.transactions t LEFT JOIN main.transaction_declarations d ON d.tx=t.id",
        )
        .map_err(|_| mismatch())?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let tx: i64 = row.get(0)?;
        let recorded: Option<String> = row.get(1).map_err(|_| mismatch())?;
        let text: Option<String> = row.get(2).map_err(|_| mismatch())?;
        let recorded = recorded.ok_or_else(missing)?;
        if recorded != digest(tx, text.as_deref())? {
            return Err(mismatch());
        }
    }
    let orphan: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.transaction_declarations d \
         LEFT JOIN main.transactions t ON t.id=d.tx WHERE t.id IS NULL)",
        [],
        |r| r.get(0),
    )?;
    if orphan {
        return Err(mismatch());
    }
    Ok(())
}
