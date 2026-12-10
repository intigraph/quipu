//! Incremental home-feed refresh with a durable, locally fenced receipt.
//!
//! Home holds its owner admission and registry writer throughout. Local rows,
//! cut and receipt commit together; home then records the same receipt and
//! baseline. A crash between files leaves a fenced local receipt. Retry proves
//! it against home history (or home's committed receipt) before releasing it.
use std::path::Path;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{MiniForkEntry, read, writable};
use crate::{Error, Result, Store, graph_catalog::GraphSetCatalog, mini_quipu_refusal::Refusal};

#[path = "mini_quipu_refresh_apply.rs"]
mod apply;

const LOCAL: &str = "CREATE TABLE IF NOT EXISTS mini_refresh_pending (
    id INTEGER PRIMARY KEY CHECK(id=1), receipt TEXT NOT NULL
);";
const HOME: &str = "CREATE TABLE IF NOT EXISTS mini_refresh_receipts (
    name TEXT NOT NULL, head INTEGER NOT NULL, receipt TEXT NOT NULL,
    PRIMARY KEY(name,head)
);";

/// Result of a completed refresh. Reconciliation returns the original counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshReceipt {
    /// Authoritative registration before refresh.
    pub before: MiniForkEntry,
    /// New home cut and merge baseline, committed with the local rows.
    pub after: MiniForkEntry,
    /// Local head admitted before applying the feed.
    pub old_head: i64,
    /// Local head after apply; absent only in the prepared local receipt.
    pub new_head: Option<i64>,
    /// Number of writable-member feed records applied.
    pub rows_applied: usize,
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::Serialization(e.to_string()))
}

fn pending(store: &Store) -> Result<Option<RefreshReceipt>> {
    if !super::super::has_table(store, "mini_refresh_pending")? {
        return Ok(None);
    }
    let text: Option<String> = store
        .conn
        .query_row(
            "SELECT receipt FROM mini_refresh_pending WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    text.map(|text| {
        serde_json::from_str(&text).map_err(|_| {
            Refusal::RefreshPending.error("malformed refresh receipt; keep the mini frozen")
        })
    })
    .transpose()
}

/// Merge and proposal admission: local provenance cannot acknowledge a refresh.
pub fn check_local(store: &Store) -> Result<()> {
    if pending(store)?.is_some() {
        return Err(Refusal::RefreshPending.error("refresh must be reconciled with home first"));
    }
    Ok(())
}

fn fence(store: &Store, install: bool) -> Result<()> {
    for table in ["facts", "transactions"] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            let name = format!("mini_refresh_{table}_{op}");
            let sql = if install {
                format!(
                    "CREATE TRIGGER IF NOT EXISTS {name} BEFORE {op} ON {table} \
                    BEGIN SELECT RAISE(ABORT, 'refresh-pending'); END;"
                )
            } else {
                format!("DROP TRIGGER IF EXISTS {name}")
            };
            store.conn.execute_batch(&sql)?;
        }
    }
    Ok(())
}

fn save_local(store: &Store, receipt: &RefreshReceipt) -> Result<()> {
    store.conn.execute_batch(LOCAL)?;
    store.conn.execute(
        "INSERT OR REPLACE INTO mini_refresh_pending VALUES (1,?1)",
        [encode(receipt)?],
    )?;
    Ok(())
}

fn digest(store: &Store, entry: &MiniForkEntry, head: i64) -> Result<String> {
    super::super::live_digest_with_budget(store, head, &entry.writable, entry.base_row_budget)
}

fn clean(mini: &Store, entry: &MiniForkEntry) -> Result<i64> {
    let head = mini.latest_tx_id()?;
    let materialized: Option<i64> = mini.conn.query_row(
        "SELECT MAX(id) FROM transactions WHERE source=?1",
        [format!("mini-quipu:{}", entry.name)],
        |r| r.get(0),
    )?;
    let (expected_head, expected_digest) = match (&entry.last_merge, entry.merged_head) {
        (Some(last), Some(merged)) if last.held == 0 => (Some(merged), &last.head_digest),
        (None, None) => (materialized, &entry.base_digest),
        _ => return Err(Refusal::RefreshUnmerged.error("merge held changes before refresh")),
    };
    if expected_head != Some(head) || digest(mini, entry, head)? != *expected_digest {
        return Err(Refusal::RefreshUnmerged.error("merge pending local changes before refresh"));
    }
    Ok(head)
}

fn descriptor(store: &Store) -> Result<MiniForkEntry> {
    let text: String = store.conn.query_row(
        "SELECT entry FROM mini_quipu_identity WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    serde_json::from_str(&text).map_err(|_| Refusal::WrongOwner.error("invalid mini descriptor"))
}

/// Refresh an existing, cold mini from the legacy owner's writable-member feed.
/// The same command resumes a fenced refresh after a crash. No file is re-forked.
pub fn refresh_on_legacy(
    catalog: &GraphSetCatalog,
    home: &mut Store,
    path: &Path,
    name: &str,
) -> Result<RefreshReceipt> {
    home.ownership_operation(|home| refresh(home, catalog, path, name, |_| Ok(())))
}

impl super::super::GraphSetOwner {
    /// Refresh through the admitted owner writer, including placement and fence checks.
    pub fn refresh_mini_quipu(&self, path: &Path, name: &str) -> Result<RefreshReceipt> {
        self.mini_recovery(|home| refresh_on_legacy(&self.catalog, home, path, name))
    }
}

// A phase hook permits deterministic process-boundary failure tests.
fn refresh(
    home: &mut Store,
    catalog: &GraphSetCatalog,
    path: &Path,
    name: &str,
    mut phase: impl FnMut(&str) -> Result<()>,
) -> Result<RefreshReceipt> {
    home.ensure_ownership_writable()?;
    let home_tx = Transaction::new_unchecked(&home.conn, TransactionBehavior::Immediate)?;
    super::super::recovery::check(home, name)?;
    let entry = super::super::mini_fork_entry(home, name)?
        .ok_or_else(|| Refusal::WrongOwner.error("mini is not registered at home"))?;
    super::super::merge::x4(catalog, &entry)?;
    let status: String = home.conn.query_row(
        "SELECT status FROM mini_quipu_forks WHERE name=?1",
        [name],
        |r| r.get(0),
    )?;
    if status != "open" || entry.base.store_id != home.store_id()? {
        return Err(Refusal::WrongOwner.error("refresh requires the open home registration"));
    }
    apply::serve(home, &entry, entry.base.local_tx)?;
    let inspected = read::open_strict(path, || {})?;
    let recorded = descriptor(&inspected)?;
    if inspected.store_id()? != entry.store_id || inspected.log_epoch()? != entry.log_epoch {
        return Err(Refusal::WrongOwner.error("refresh file identity differs from home"));
    }
    let resume = pending(&inspected)?;
    let recovering = resume.is_some();
    let mut expected_recorded = recorded.clone();
    let expected = match &resume {
        Some(r) if r.before == entry || r.after == entry => {
            if r.new_head.is_some() {
                &r.after
            } else {
                &r.before
            }
        }
        Some(_) => {
            return Err(Refusal::RefreshPending.error("refresh does not match home registration"));
        }
        None => &entry,
    };
    expected_recorded.merged_head = expected.merged_head;
    expected_recorded.last_merge = expected.last_merge.clone();
    if &expected_recorded != expected {
        return Err(Refusal::WrongOwner.error("refresh descriptor differs from home"));
    }
    drop(inspected);
    let mini = writable::open(path, &recorded)?;
    if super::super::retire::fenced(mini.store())?.is_some() {
        return Err(Refusal::RetiredFence.error("a retired mini cannot refresh"));
    }
    let local = mini.store();
    crate::mini_declaration_binding::verify(&local.conn)?;
    let shapes = local.get_combined_shapes()?.unwrap_or_default();
    if crate::client_changeset::digest(shapes.as_bytes()) != entry.shapes_hash {
        return Err(Refusal::ShapePinDrift.error("mini shapes differ from their home pin"));
    }
    let mut receipt = match resume {
        Some(receipt) => receipt,
        None => {
            let tx = Transaction::new_unchecked(&local.conn, TransactionBehavior::Immediate)?;
            let old_head = clean(local, &entry)?;
            apply::serve(home, &entry, home.latest_tx_id()?)?;
            let mut after = entry.clone();
            after.base.local_tx = home.latest_tx_id()?;
            after.base_digest = digest(home, &entry, after.base.local_tx)?;
            after.merged_head = None;
            after.last_merge = None;
            if after == entry {
                return Ok(RefreshReceipt {
                    before: entry.clone(),
                    after,
                    old_head,
                    new_head: Some(old_head),
                    rows_applied: 0,
                });
            }
            let receipt = RefreshReceipt {
                before: entry.clone(),
                after,
                old_head,
                new_head: None,
                rows_applied: 0,
            };
            save_local(local, &receipt)?;
            fence(local, true)?;
            tx.commit()?;
            phase("prepared")?;
            receipt
        }
    };
    if entry == receipt.before {
        apply::serve(home, &entry, receipt.after.base.local_tx)?;
        let mut expected = entry.clone();
        expected.base.local_tx = receipt.after.base.local_tx;
        expected.base_digest = if recovering {
            digest(home, &entry, expected.base.local_tx)?
        } else {
            receipt.after.base_digest.clone()
        };
        expected.merged_head = None;
        expected.last_merge = None;
        if expected != receipt.after {
            return Err(Refusal::ReforkRequired.error("home cannot prove the prepared refresh cut"));
        }
        if receipt.new_head.is_none() {
            if recovering && clean(local, &entry)? != receipt.old_head {
                return Err(
                    Refusal::RefreshUnmerged.error("local state changed during refresh recovery")
                );
            }
            apply::apply(home, local, &mut receipt, &mut phase)?;
        } else {
            verify_applied(local, &receipt, true)?;
        }
        home.conn.execute_batch(HOME)?;
        home.conn.execute(
            "INSERT INTO mini_refresh_receipts VALUES (?1,?2,?3)",
            params![name, receipt.new_head, encode(&receipt)?],
        )?;
        home.conn.execute(
            "UPDATE mini_quipu_forks SET entry=?1 WHERE name=?2",
            params![encode(&receipt.after)?, name],
        )?;
    } else {
        // Local provenance alone never advances home. Only home's exact durable
        // receipt admits the crash-after-home-commit completion path.
        let found: Option<String> = if super::super::has_table(home, "mini_refresh_receipts")? {
            home.conn
                .query_row(
                    "SELECT receipt FROM mini_refresh_receipts WHERE name=?1 AND head=?2",
                    params![name, receipt.new_head],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            None
        };
        if entry != receipt.after || found.as_deref() != Some(encode(&receipt)?.as_str()) {
            return Err(Refusal::RefreshPending.error("home has not acknowledged this refresh"));
        }
        verify_applied(local, &receipt, true)?;
    }
    home_tx.commit()?;
    phase("home-committed")?;
    let tx = Transaction::new_unchecked(&local.conn, TransactionBehavior::Immediate)?;
    verify_applied(local, &receipt, false)?;
    fence(local, false)?;
    local
        .conn
        .execute("DELETE FROM mini_refresh_pending WHERE id=1", [])?;
    tx.commit()?;
    Ok(receipt)
}

fn verify_applied(local: &Store, receipt: &RefreshReceipt, check_digest: bool) -> Result<()> {
    if receipt.new_head != Some(local.latest_tx_id()?)
        || descriptor(local)? != receipt.after
        || check_digest
            && digest(local, &receipt.after, local.latest_tx_id()?)? != receipt.after.base_digest
    {
        return Err(Refusal::RefreshPending.error("local refresh result cannot be verified"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "mini_quipu_refresh_tests.rs"]
mod tests;
