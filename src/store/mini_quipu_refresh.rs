//! Recoverable home-feed refresh. The home intent is authoritative; local
//! rows and identity move in one transaction behind a persistent writer fence.
use super::{GraphSetOwner, MiniForkEntry, has_table, local::MiniQuipu};
use crate::{Error, Result, Store, mini_quipu_refusal::Refusal};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[path = "mini_quipu_refresh_replay.rs"]
mod replay;
#[path = "mini_quipu_refresh_reset.rs"]
mod reset;
#[path = "mini_quipu_refresh_state.rs"]
mod state;

/// Committed refresh evidence; source positions are home transaction ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshReceipt {
    /// Unique retained intent, also used for crash recovery.
    pub id: String,
    /// Previous home cut.
    pub from: i64,
    /// New home cut.
    pub through: i64,
    /// Feed records replayed, including retractions.
    pub rows_applied: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Intent {
    old: MiniForkEntry,
    next: MiniForkEntry,
    before: i64,
    resets: Vec<reset::Reset>,
    records: Vec<serde_json::Value>,
    receipt: RefreshReceipt,
}

fn refused(reason: Refusal, detail: &str) -> Error {
    reason.error(format!("mini refresh: {detail}"))
}

/// Refuse competing lifecycle operations while a retained refresh is pending.
pub(super) fn check(home: &Store, name: &str) -> Result<()> {
    if has_table(home, "mini_refresh_intents")?
        && home
            .conn
            .prepare("SELECT 1 FROM mini_refresh_intents WHERE name=?1 AND complete=0")?
            .exists([name])?
    {
        return Err(refused(Refusal::RefreshPending, "resume refresh first"));
    }
    Ok(())
}

/// Refresh an existing clean mini owned by the legacy file. A failed call
/// can retain a fenced intent: retry this same operation to reconcile it.
pub fn refresh_on_legacy(
    catalog: &crate::graph_catalog::GraphSetCatalog,
    home: &mut Store,
    path: &Path,
    name: &str,
    timestamp: &str,
) -> Result<RefreshReceipt> {
    refresh(home, catalog, path, name, timestamp, |_| Ok(()))
}

impl GraphSetOwner {
    /// Refresh through this owner's admitted writer, placement and fence gates.
    pub fn refresh_mini_quipu(
        &self,
        path: &Path,
        name: &str,
        timestamp: &str,
    ) -> Result<RefreshReceipt> {
        self.mini_recovery(|home| refresh_on_legacy(&self.catalog, home, path, name, timestamp))
    }
}

fn refresh(
    home: &mut Store,
    catalog: &crate::graph_catalog::GraphSetCatalog,
    path: &Path,
    name: &str,
    timestamp: &str,
    mut fault: impl FnMut(&str) -> Result<()>,
) -> Result<RefreshReceipt> {
    let mut retained = false;
    let result = home.ownership_operation(|home| {
        home.ensure_ownership_writable()?;
        let home_tx = Transaction::new_unchecked(&home.conn, TransactionBehavior::Immediate)?;
        let entry = super::mini_fork_entry(home, name)?
            .ok_or_else(|| refused(Refusal::WrongOwner, "registration absent"))?;
        state::admit(home, catalog, &entry)?;
        super::recovery::check(home, name)?;
        if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file()) {
            return Err(refused(
                Refusal::WrongOwner,
                "existing regular mini file required",
            ));
        }
        let mut mini = MiniQuipu::open(path, &entry)?;
        let pending = state::load(home, name)?;
        let local = state::marker(mini.store())?;
        retained = local.is_some();
        // An applied local marker may outlive the home commit. Only the
        // matching home intent, never the local entry, authorizes recovery.
        if let Some((intent, complete)) = pending
            && (!complete || local.as_deref() == Some(intent.receipt.id.as_str()))
        {
            retained = true;
            state::validate_intent(home, &entry, &intent, complete)?;
            home_tx.commit()?;
            if !complete {
                replay::apply(&mut mini, &intent, timestamp, &mut fault)?;
                fault("after-local-commit")?;
                state::finish(home, &intent)?;
            }
            state::thaw(mini.store(), &intent.receipt.id)?;
            return Ok(intent.receipt);
        }
        let local_tx =
            Transaction::new_unchecked(&mini.store().conn, TransactionBehavior::Immediate)?;
        // A fence left before home intent commit carries no authority. The
        // authoritative registry and clean-state checks below are repeated.
        if local.is_some() {
            state::remove_fence(mini.store())?;
        }
        let intent = replay::prepare(home, &mini, timestamp)?;
        state::fence(mini.store(), &intent.receipt.id)?;
        local_tx.commit()?;
        retained = true;
        fault("after-local-fence")?;
        state::retain(home, &intent)?;
        home_tx.commit()?;
        fault("after-home-intent")?;
        replay::apply(&mut mini, &intent, timestamp, &mut fault)?;
        fault("after-local-commit")?;
        state::finish(home, &intent)?;
        fault("after-home-commit")?;
        state::thaw(mini.store(), &intent.receipt.id)?;
        Ok(intent.receipt)
    });
    match result {
        Err(cause) if retained => Err(Error::MiniQuipuRollbackUnknown {
            stage: "refresh-reconcile",
            message: format!("{cause}; refresh may retain a fenced intent; retry refresh"),
            cause: Box::new(cause),
        }),
        other => other,
    }
}

#[cfg(test)]
#[path = "mini_quipu_refresh_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mini_quipu_refresh_cost_tests.rs"]
mod cost_tests;
