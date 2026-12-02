//! Qualified reader selection at the public owner/legacy merge boundary.
use super::{
    GraphSetCatalog, GraphSetOwner, MergeBack, MergeRequest, Owner, Path, Result, Store, merge,
};

/// Merge a mini-Quipu whose writable members are on the legacy file.
/// Re-verifies the path against HOME registry identity, even after local recorded opening.
pub fn merge_on_legacy(
    catalog: &GraphSetCatalog,
    legacy: &mut Store,
    path: &Path,
    req: &MergeRequest<'_>,
) -> Result<MergeBack> {
    merge(legacy, catalog, path, req, false)
}

/// Merge a cold mini without creating SQLite sidecars in its directory.
/// Uses the ordinary merge key, admission, planner and transaction. The owner
/// must keep local writing frozen until the result is reconciled.
pub fn merge_cold_on_legacy(
    catalog: &GraphSetCatalog,
    legacy: &mut Store,
    path: &Path,
    req: &MergeRequest<'_>,
) -> Result<MergeBack> {
    merge(legacy, catalog, path, req, true)
}

impl GraphSetOwner {
    /// Merge a mini-Quipu back through this owner's one writer.
    /// Re-verifies against HOME registry identity; recorded handles grant no home authority.
    pub fn merge_mini_quipu(&self, path: &Path, req: &MergeRequest<'_>) -> Result<MergeBack> {
        self.merge_mini_with_reader(path, req, false)
    }

    /// Merge a cold, locally frozen mini without creating its SQLite sidecars.
    /// The ordinary merge algorithm, key and writer admission are unchanged.
    pub fn merge_mini_quipu_cold(&self, path: &Path, req: &MergeRequest<'_>) -> Result<MergeBack> {
        self.merge_mini_with_reader(path, req, true)
    }

    fn merge_mini_with_reader(
        &self,
        path: &Path,
        req: &MergeRequest<'_>,
        cold: bool,
    ) -> Result<MergeBack> {
        let _admission = self.owner.admit()?;
        let mut store = self.owner.writer.owned()?;
        self.owner.placement.verify()?;
        Owner::check_identity(self.owner.catalog_route(), &store)?;
        merge(&mut store, &self.catalog, path, req, cold)
    }
}
