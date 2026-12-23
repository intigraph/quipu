//! The as-of cut of one routed graph-set owner, at its published head.

use std::path::Path;

use super::support::{frozen_pack, spool_allowance};
use super::{Cut, CutError, Limits, Request, cut_at, invalid};
use crate::Result;
use crate::store::graph_owner::OwnerSnapshot;

/// The spool of one owner cut, with its disk allowance fixed. Open it before
/// the owner's snapshot: listing the directory must not extend the time in
/// which that snapshot pins the WAL.
#[derive(Debug)]
pub struct OwnerSpool<'a> {
    dir: &'a Path,
    allowance: u64,
}

impl<'a> OwnerSpool<'a> {
    /// # Errors
    ///
    /// [`CutError::Aborted`] when the quota or the free disk leaves nothing.
    pub fn open(dir: &'a Path, limits: &Limits) -> std::result::Result<Self, CutError> {
        let allowance = spool_allowance(dir, limits)?;
        Ok(Self { dir, allowance })
    }
}

/// Take a cut from one published snapshot of a routed owner.
///
/// The manifest's `source` and `watermark_tx` are the owner's store identity,
/// log epoch and published local transaction: the three values an owner stream
/// resumes from. A transaction the owner has applied but not published is not
/// in the cut, and `source_head_tx` does not disclose it. Every ceiling of
/// [`super::cut`] applies, and the time and WAL ceilings count from the moment
/// the snapshot was pinned, not from this call. The snapshot ends with the
/// scan, on every path.
///
/// # Errors
///
/// As [`super::cut`]. A frozen graph is refused, because the owner stream
/// cannot continue one, and so is an explicit `tx`: an owner cut has one
/// published head.
pub fn cut_owner(
    snapshot: OwnerSnapshot,
    request: &Request,
    spool: &OwnerSpool<'_>,
    limits: &Limits,
) -> std::result::Result<Cut, CutError> {
    cut_owner_with_control(snapshot, request, spool, limits, |_| Ok(()))
}

/// [`cut_owner`] with the test hook of [`super::cut_with_control`].
pub(crate) fn cut_owner_with_control(
    snapshot: OwnerSnapshot,
    request: &Request,
    spool: &OwnerSpool<'_>,
    limits: &Limits,
    during: impl FnMut(usize) -> Result<()>,
) -> std::result::Result<Cut, CutError> {
    let store = snapshot.store();
    if request.tx.is_some() {
        return Err(invalid("an owner cut is taken at its published head only"));
    }
    for iri in request.graphs.iter().chain(&request.context_graphs) {
        if frozen_pack(store, iri)?.is_some() {
            return Err(invalid(format!(
                "graph is frozen into a pack, which an owner cut cannot serve yet: {iri}"
            )));
        }
    }
    let pinned = (
        snapshot.published_tx(),
        snapshot.pinned_since().clone(),
        spool.allowance,
    );
    let cut = cut_at(store, request, spool.dir, limits, Some(pinned), during);
    // A cut that stopped early leaves the snapshot open: close it here.
    drop(snapshot);
    cut
}
