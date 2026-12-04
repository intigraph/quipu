//! Read-only reconciliation with the merge path's existing exact retry key.
use super::super::{GraphSetOwner, MiniForkEntry, local::StoreCursor};
use super::{MergeReceipt, MergeRequest, resolved_digest};
use crate::{Error, Result, Store, graph_catalog::GraphSetCatalog};
use rusqlite::{OptionalExtension, params};

pub(super) const RECEIPT_BY_KEY: &str = "SELECT receipt FROM mini_quipu_merges \
    WHERE name=?1 AND incoming=?2 AND decisions=?3 AND mode=?4 AND resolved=?5";

/// Frozen native retry key. Build before sending a merge and retain until its
/// outcome is reconciled. Numeric coordinates without an identity are refused.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReceiptKey {
    name: String,
    incoming: String,
    decisions: String,
    mode: String,
    resolved: String,
    store_id: String,
    log_epoch: String,
}

impl ReceiptKey {
    /// Derive exactly the key used by merge; never derives a merge ID or writes.
    pub fn new(cursor: &StoreCursor, request: &MergeRequest<'_>) -> Result<Self> {
        if cursor.tx < 0 || cursor.store_id.is_empty() || cursor.log_epoch.is_empty() {
            return Err(super::super::invalid(
                crate::mini_quipu_refusal::InputCause::ReceiptCursor,
            ));
        }
        Ok(Self {
            name: request.name.to_owned(),
            incoming: format!("{}@{}#{}", cursor.store_id, cursor.log_epoch, cursor.tx),
            decisions: request
                .decided
                .map_or_else(|| crate::share::sha256(b"[]"), |d| d.1.to_owned()),
            mode: request.mode.code().to_owned(),
            resolved: resolved_digest(request.decided.map(|d| d.0)),
            store_id: cursor.store_id.clone(),
            log_epoch: cursor.log_epoch.clone(),
        })
    }

    /// Exact portable retry key. It remains usable after the plan changes or
    /// the mini file is removed; no current-state decision remapping is needed.
    pub fn with_decisions(
        cursor: &StoreCursor,
        request: &MergeRequest<'_>,
        file: &super::decisions::DecisionFile,
    ) -> Result<Self> {
        super::decisions::check_request(request, file)?;
        let mut key = Self::new(cursor, request)?;
        let digest = file.digest()?;
        key.decisions = format!("portable-v1:{digest}");
        key.resolved = digest;
        Ok(key)
    }

    pub(super) fn parts(&self) -> [&str; 5] {
        [
            &self.name,
            &self.incoming,
            &self.decisions,
            &self.mode,
            &self.resolved,
        ]
    }
}

fn admit(home: &Store, entry: &MiniForkEntry, key: &ReceiptKey) -> Result<()> {
    if home.store_id()? != entry.base.store_id
        || home.log_epoch()? != entry.base.log_epoch
        || entry.store_id != key.store_id
        || entry.log_epoch != key.log_epoch
    {
        return Err(super::refused(
            super::MergeRefusal::ForeignEpoch,
            "receipt key or home identity differs from the registered fork",
        ));
    }
    Ok(())
}

fn lookup(
    home: &Store,
    catalog: &GraphSetCatalog,
    key: &ReceiptKey,
) -> Result<Option<MergeReceipt>> {
    // Bind registry, exact row and history verification to one read snapshot.
    home.require_ownership()?;
    let _snapshot = if home.conn.is_autocommit() {
        Some(home.conn.unchecked_transaction()?)
    } else {
        None
    };
    let Some(entry) = super::super::mini_fork_entry(home, &key.name)? else {
        return Ok(None);
    };
    admit(home, &entry, key)?;
    super::x4(catalog, &entry)?;
    if !super::super::has_table(home, "mini_quipu_merges")? {
        return Ok(None);
    }
    let [name, incoming, decisions, mode, resolved] = key.parts();
    let encoded: Option<String> = home
        .conn
        .query_row(
            RECEIPT_BY_KEY,
            params![name, incoming, decisions, mode, resolved],
            |row| row.get(0),
        )
        .optional()?;
    let Some(encoded) = encoded else {
        return Ok(None);
    };
    let receipt: MergeReceipt =
        serde_json::from_str(&encoded).map_err(|e| Error::Serialization(e.to_string()))?;
    if receipt.incoming != incoming {
        return Err(Error::CannotVerify(
            "receipt incoming differs from its stored key".into(),
        ));
    }
    let verified = super::super::retire::verify_receipts(home, name)?;
    if !verified.contains(&receipt) {
        return Err(Error::CannotVerify(
            "exact-key receipt was not verified".into(),
        ));
    }
    Ok(Some(receipt))
}

/// Read the existing legacy participant explicitly. Missing means UNKNOWN to a
/// caller, never proof a merge failed or permission to resend it.
pub fn lookup_on_legacy(
    catalog: &GraphSetCatalog,
    home: &Store,
    key: &ReceiptKey,
) -> Result<Option<MergeReceipt>> {
    home.require_ownership()?;
    let _snapshot = if home.conn.is_autocommit() {
        Some(home.conn.unchecked_transaction()?)
    } else {
        None
    };
    let entry = super::super::mini_fork_entry(home, &key.name)?;
    if let Some(entry) = entry {
        let graphs: Vec<_> = entry.writable.iter().map(String::as_str).collect();
        let groups = catalog.plan_read(&graphs)?;
        if groups.len() != 1 || groups[0].owner.graph != crate::schema::ROOT_GRAPH_IRI {
            return Err(super::super::invalid(
                crate::mini_quipu_refusal::InputCause::ReceiptOwner,
            ));
        }
    }
    lookup(home, catalog, key)
}

impl GraphSetOwner {
    /// Reconcile a frozen merge input on an authorized read-only owner snapshot.
    /// Works after retirement and requires no mini file or writable home handle.
    pub fn lookup_mini_receipt(&self, key: &ReceiptKey) -> Result<Option<MergeReceipt>> {
        self.owner.read(|home| lookup(home, &self.catalog, key))
    }
}
