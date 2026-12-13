//! Local identity admission; recorded provenance never grants home authority.
use super::{MiniForkEntry, MiniQuipu, classified, invalid};
use crate::{Result, Store, mini_quipu_refusal::Refusal};
use std::path::Path;

/// Where the entry used to admit a mini came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentitySource {
    /// Supplied by home (including fresh materialization).
    Home,
    /// Read from the mini itself; local proposal authority only.
    Recorded,
}

pub(super) fn check(store: &Store, entry: &MiniForkEntry) -> Result<()> {
    let own = store.store_id()?;
    let recorded: Option<String> = if super::super::has_table(store, "mini_quipu_identity")? {
        store
            .conn
            .query_row(
                "SELECT store_id FROM mini_quipu_identity WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .ok()
    } else {
        None
    };
    if own == entry.base.store_id || recorded.as_deref() != Some(own.as_str()) {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::WrongOwner,
            "not a mini-Quipu: store_id survives a file copy, so a copied home file \
                 keeps the home identity and carries no minted identity",
        ));
    }
    if own != entry.store_id || store.log_epoch()? != entry.log_epoch {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::WrongOwner,
            "the file's identity or epoch differs from the registry entry",
        ));
    }
    Ok(())
}

impl MiniQuipu {
    /// Inspect local provenance before a writable open can migrate an older mini.
    /// This grants no home authority. Recheck the descriptor on the opened handle.
    pub fn recorded_entry_read_only(path: &Path) -> Result<MiniForkEntry> {
        let path = path
            .to_str()
            .ok_or_else(|| invalid(crate::mini_quipu_refusal::InputCause::PathEncoding))?;
        let store = Store::open_read_only(path)?;
        let entry = recorded_entry(&store)?;
        check(&store, &entry)?;
        Ok(entry)
    }

    /// Open using the entry recorded at materialization.
    ///
    /// local proposal mode only; a mini vouching for itself is not authority.
    /// Missing or malformed identity records refuse without fallback.
    /// Home merge and retirement reopen the path against the home registry,
    /// never using this handle's entry as authority.
    pub fn open_recorded(path: &Path) -> Result<Self> {
        let path = path
            .to_str()
            .ok_or_else(|| invalid(crate::mini_quipu_refusal::InputCause::PathEncoding))?;
        let store = Store::open(path)?;
        let entry = recorded_entry(&store)?;
        check(&store, &entry)?;
        Ok(Self {
            store,
            entry,
            identity_source: IdentitySource::Recorded,
        })
    }

    /// Provenance of the entry used when opening this handle.
    pub fn identity_source(&self) -> IdentitySource {
        self.identity_source
    }
}

fn recorded_entry(store: &Store) -> Result<MiniForkEntry> {
    let failure = || Refusal::WrongOwner.error("missing or malformed recorded mini-Quipu entry");
    if !super::super::has_table(store, "mini_quipu_identity")? {
        return Err(failure());
    }
    let json: String = store
        .conn
        .query_row(
            "SELECT entry FROM mini_quipu_identity WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| failure())?;
    serde_json::from_str(&json).map_err(|_| failure())
}
