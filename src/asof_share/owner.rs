//! The as-of cut of one routed graph-set owner, at its published head.

use std::path::Path;

use super::support::frozen_pack;
use super::{Cut, CutError, Limits, Request, cut_at, invalid};
use crate::Result;
use crate::store::graph_owner::OwnerSnapshot;

/// Take a cut from one published snapshot of a routed owner.
///
/// The manifest's `source` and `watermark_tx` are the owner's store identity,
/// log epoch and published local transaction: the three values an owner stream
/// resumes from. A transaction the owner has applied but not published is not
/// in the cut, and `source_head_tx` does not disclose it. Every ceiling of
/// [`super::cut`] applies. The snapshot ends with the scan, on every path.
///
/// # Errors
///
/// As [`super::cut`]. A frozen graph is refused, because the owner stream
/// cannot continue one, and so is an explicit `tx`: an owner cut has one
/// published head.
pub fn cut_owner(
    snapshot: OwnerSnapshot,
    request: &Request,
    spool_dir: &Path,
    limits: &Limits,
) -> std::result::Result<Cut, CutError> {
    cut_owner_with_control(snapshot, request, spool_dir, limits, |_| Ok(()))
}

/// [`cut_owner`] with the test hook of [`super::cut_with_control`].
pub(crate) fn cut_owner_with_control(
    snapshot: OwnerSnapshot,
    request: &Request,
    spool_dir: &Path,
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
    let published = Some(snapshot.published_tx());
    let cut = cut_at(store, request, spool_dir, limits, published, during);
    // A cut that stopped early leaves the snapshot open: close it here.
    drop(snapshot);
    cut
}
