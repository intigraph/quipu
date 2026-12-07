//! Owner-bound registry discovery and exclusive recovery leases.
use super::{MiniForkEntry, has_table, merge::MergeReceipt};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

const LEASES: &str = "CREATE TABLE IF NOT EXISTS mini_recovery_leases (
    name TEXT PRIMARY KEY, token TEXT NOT NULL, principal TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);";

fn refused(detail: &str) -> Error {
    crate::mini_quipu_refusal::Refusal::RecoveryLease
        .error(format!("mini recovery refused: {detail}"))
}

fn scope(home: &Store, owner: &str, epoch: &str) -> Result<()> {
    home.require_ownership()?;
    if home.store_id()? != owner || home.log_epoch()? != epoch {
        return Err(crate::mini_quipu_refusal::Refusal::WrongOwner
            .error("mini recovery owner scope mismatch"));
    }
    Ok(())
}

fn now() -> Result<i64> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| refused("clock unavailable"))?
        .as_secs();
    i64::try_from(seconds).map_err(|_| refused("clock out of range"))
}

/// A complete registry snapshot. Errors never become partial success.
#[derive(Debug, Serialize)]
pub struct Listing {
    /// Wire contract.
    pub schema: &'static str,
    /// Exact home lineage and epoch.
    pub owner: String,
    /// Exact home epoch.
    pub log_epoch: String,
    /// All registrations, including retired registrations.
    pub registrations: Vec<Registration>,
    /// True only after every row and receipt was read in one snapshot.
    pub complete: bool,
    /// This API applies no row limit.
    pub truncated: bool,
    /// Number of registrations covered by the snapshot.
    pub total: usize,
    /// Older registries may predate materialization receipts.
    pub lifecycle_complete: bool,
}

/// One registration; materialization on older stores is explicitly unknown.
#[derive(Debug, Serialize)]
pub struct Registration {
    /// Includes name, file identity and base cut.
    pub entry: MiniForkEntry,
    /// Registered, materialized, merge-held, merged, retired, or unknown.
    pub state: String,
    /// Last durable merge receipt, even when it wrote no member facts.
    pub last_receipt: Option<MergeReceipt>,
}

/// List exactly one physical owner's registrations in one read snapshot.
pub fn list(home: &Store, owner: &str, epoch: &str) -> Result<Listing> {
    let tx = home.conn.unchecked_transaction()?;
    scope(home, owner, epoch)?;
    let mut registrations = Vec::new();
    if has_table(home, "mini_quipu_forks")? {
        let mut statement =
            tx.prepare("SELECT entry, status FROM mini_quipu_forks ORDER BY name")?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (json, status) = row?;
            let entry: MiniForkEntry =
                serde_json::from_str(&json).map_err(|e| Error::Serialization(e.to_string()))?;
            if entry.base.store_id != owner || entry.base.log_epoch != epoch {
                return Err(refused("registration scope mismatch"));
            }
            let last_receipt = super::retire::verify_receipts(home, &entry.name)?.pop();
            let state = if status == "retired" {
                "retired"
            } else if last_receipt.as_ref().is_some_and(|r| r.held > 0) {
                "merge-held"
            } else if last_receipt.is_some() {
                "merged"
            } else if has_table(home, "mini_materializations")? {
                if tx
                    .prepare("SELECT 1 FROM mini_materializations WHERE name=?1")?
                    .exists([&entry.name])?
                {
                    "materialized"
                } else if has_table(home, "mini_registration_receipts")?
                    && tx
                        .prepare("SELECT 1 FROM mini_registration_receipts WHERE name=?1")?
                        .exists([&entry.name])?
                {
                    "registered"
                } else {
                    "unknown"
                }
            } else {
                "unknown"
            };
            registrations.push(Registration {
                entry,
                state: state.into(),
                last_receipt,
            });
        }
    }
    tx.commit()?;
    let lifecycle_complete = registrations.iter().all(|r| r.state != "unknown");
    Ok(Listing {
        schema: "quipu-mini-list/v1",
        owner: owner.into(),
        log_epoch: epoch.into(),
        lifecycle_complete,
        total: registrations.len(),
        registrations,
        complete: true,
        truncated: false,
    })
}

/// Durable exclusive lease. The opaque token authorizes its hold receipt.
#[derive(Debug, Serialize)]
pub struct Lease {
    /// Versioned response.
    pub schema: &'static str,
    /// Home store lineage.
    pub owner: String,
    /// Home epoch.
    pub log_epoch: String,
    /// Registration name.
    pub name: String,
    /// Authenticated recoverer, supplied by the trusted adapter.
    pub principal: String,
    /// Opaque capability; never infer it from a principal name.
    pub token: String,
    /// Server-clock Unix seconds.
    pub expires_at: i64,
}

/// Caller must already be authorized to control this owner. Scope is checked
/// independently; a principal string alone never grants owner authority.
pub fn acquire(
    home: &mut Store,
    owner: &str,
    epoch: &str,
    name: &str,
    principal: &str,
    seconds: u32,
) -> Result<Lease> {
    acquire_at(home, owner, epoch, name, principal, seconds, now()?)
}

fn acquire_at(
    home: &mut Store,
    owner: &str,
    epoch: &str,
    name: &str,
    principal: &str,
    seconds: u32,
    at: i64,
) -> Result<Lease> {
    if principal.is_empty() || !(1..=3600).contains(&seconds) {
        return Err(refused(
            "principal and lease duration (1..3600 seconds) required",
        ));
    }
    home.ownership_operation(|home| {
        let tx = Transaction::new_unchecked(&home.conn, TransactionBehavior::Immediate)?;
        scope(home, owner, epoch)?;
        home.ensure_ownership_writable()?;
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM mini_quipu_forks WHERE name=?1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        if status.as_deref() != Some("open") {
            return Err(refused("registration not open"));
        }
        tx.execute_batch(LEASES)?;
        check_at(home, name, at)?;
        let token: String = tx.query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))?;
        let expires_at = at
            .checked_add(i64::from(seconds))
            .ok_or_else(|| refused("expiry out of range"))?;
        tx.execute(
            "INSERT OR REPLACE INTO mini_recovery_leases VALUES (?1,?2,?3,?4)",
            params![name, token, principal, expires_at],
        )?;
        tx.commit()?;
        Ok(Lease {
            schema: "quipu-mini-recovery-lease/v1",
            owner: owner.into(),
            log_epoch: epoch.into(),
            name: name.into(),
            principal: principal.into(),
            token,
            expires_at,
        })
    })
}

fn check_at(home: &Store, name: &str, at: i64) -> Result<()> {
    if has_table(home, "mini_recovery_leases")?
        && home
            .conn
            .prepare("SELECT 1 FROM mini_recovery_leases WHERE name=?1 AND expires_at>?2")?
            .exists(params![name, at])?
    {
        return Err(crate::mini_quipu_refusal::Refusal::RecoveryFenced
            .error("registration is recovery-fenced"));
    }
    Ok(())
}

/// Called only after the merge savepoint has reserved the registry writer.
pub(super) fn check(home: &Store, name: &str) -> Result<()> {
    check_at(home, name, now()?)
}

/// Finish recovery with a durable hold receipt, retaining the registration.
/// Token matching prevents an expired recoverer releasing a successor's lease.
pub fn hold(home: &mut Store, owner: &str, epoch: &str, name: &str, token: &str) -> Result<()> {
    home.ownership_operation(|home| {
        let tx = Transaction::new_unchecked(&home.conn, TransactionBehavior::Immediate)?;
        scope(home, owner, epoch)?;
        home.ensure_ownership_writable()?;
        if !has_table(home, "mini_recovery_leases")? { return Err(refused("lease absent")); }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS mini_recovery_holds (name TEXT NOT NULL, token TEXT NOT NULL, held_at INTEGER NOT NULL)")?;
        let removed = tx.execute("DELETE FROM mini_recovery_leases WHERE name=?1 AND token=?2 AND expires_at>?3", params![name, token, now()?])?;
        if removed != 1 { return Err(refused("lease absent, expired or replaced")); }
        tx.execute("INSERT INTO mini_recovery_holds VALUES (?1,?2,?3)", params![name, token, now()?])?;
        tx.commit()?;
        Ok(())
    })
}

pub(super) fn release_on_retire(home: &Store, name: &str) -> Result<()> {
    if has_table(home, "mini_recovery_leases")? {
        home.conn
            .execute("DELETE FROM mini_recovery_leases WHERE name=?1", [name])?;
    }
    Ok(())
}

pub(super) fn materialized(home: &mut Store, name: &str) -> Result<()> {
    home.ownership_operation(|home| {
        let tx = home.conn.unchecked_transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS mini_materializations (name TEXT PRIMARY KEY)",
        )?;
        tx.execute("INSERT INTO mini_materializations VALUES (?1)", [name])?;
        tx.commit()?;
        Ok(())
    })
}

impl super::GraphSetOwner {
    /// Execute recovery control through the admitted owner's writer.
    pub(super) fn mini_recovery<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let _admission = self.owner.admit()?;
        let mut store = self.owner.writer.owned()?;
        self.owner.placement.verify()?;
        super::Owner::check_identity(self.owner.catalog_route(), &store)?;
        super::super::participant::check_write_fence(&store)?;
        f(&mut store)
    }

    /// Acquire an exclusive recovery lease on this owner.
    pub fn acquire_mini_recovery(
        &self,
        name: &str,
        principal: &str,
        seconds: u32,
    ) -> Result<Lease> {
        self.mini_recovery(|home| {
            acquire(
                home,
                &home.store_id()?,
                &home.log_epoch()?,
                name,
                principal,
                seconds,
            )
        })
    }

    /// Record a hold receipt through this owner's writer.
    pub fn hold_mini_recovery(&self, name: &str, token: &str) -> Result<()> {
        self.mini_recovery(|home| hold(home, &home.store_id()?, &home.log_epoch()?, name, token))
    }
}

#[cfg(test)]
#[path = "mini_recovery_tests.rs"]
mod tests;
