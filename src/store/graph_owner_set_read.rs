//! Logical graph selection over one strict snapshot per physical file.
use super::*;
use std::{collections::BTreeMap, time::Instant};

/// Source-only read dataset. No HTTP mount, route publication or read grant.
/// The initializer supplies the sole configured legacy writer and all routed
/// owners; requests select exact logical graphs and retain normal authorization.
pub struct GraphSetDataset {
    catalog: Arc<GraphSetCatalog>,
    legacy: Owner,
    routed: BTreeMap<String, Arc<GraphSetOwner>>,
    root: std::path::PathBuf,
    /// Phase 2 read-only ATTACH composition connections (aegis-n0wc.5).
    composition: Arc<crate::store::composition::CompositionPool>,
}

impl GraphSetDataset {
    /// Share admitted owners and borrow the server's sole legacy writer.
    /// No second writer, ownership lease or enrollment is opened.
    pub fn from_router(
        router: &GraphSetRouter,
        root: &Path,
        legacy: Arc<dyn LegacyWriterFence>,
        installed_policy: &str,
        allocation: crate::memory_budget::MemoryAllocation,
    ) -> Result<Self> {
        let catalog = router.catalog.clone();
        {
            let writer = legacy.writer();
            router.recheck(&writer)?;
        }
        let legacy = Owner::borrow_legacy(
            catalog.physical_pin(),
            root,
            legacy,
            installed_policy,
            Some(allocation),
        )?;
        let path = root.join(format!(
            "{}.db",
            catalog
                .physical()
                .legacy_participant()
                .ok_or_else(|| refused("explicit legacy participant required"))?
                .file_id
        ));
        let composition = crate::store::composition::CompositionPool::new(
            path.to_str()
                .ok_or_else(|| refused("legacy path is not UTF-8"))?,
            1,
            catalog.physical().budget().max_owners,
        )?;
        Ok(Self {
            catalog,
            legacy,
            routed: router.owners.clone(),
            root: root.to_path_buf(),
            composition,
        })
    }

    /// Immutable membership used by central planning; grants nothing.
    pub fn catalog(&self) -> &GraphSetCatalog {
        &self.catalog
    }

    /// Physical owner files one composed read may select: routed owners,
    /// capped by SQLite's attach ceiling, plus the legacy store.
    pub fn attach_limit(&self) -> usize {
        self.catalog.physical().budget().max_owners.min(10) + 1
    }

    /// Bind every physical owner to one immutable graph-set manifest. The same
    /// aggregate allocation must cover legacy, routed and scratch connections.
    pub fn prepare(
        catalog: Arc<GraphSetCatalog>,
        root: &Path,
        legacy: Store,
        owners: Vec<GraphSetOwner>,
        installed_policy: &str,
        allocation: crate::memory_budget::MemoryAllocation,
    ) -> Result<Self> {
        if catalog.physical().legacy_participant().is_none() {
            return Err(refused("explicit legacy participant required"));
        }
        let mut routed = BTreeMap::new();
        for owner in owners {
            let route = owner.owner.catalog_route();
            if !Arc::ptr_eq(&catalog, &owner.catalog)
                || !owner.owner.prepared_for(&catalog.physical_pin())
                || routed.contains_key(&route.graph)
            {
                return Err(refused(
                    "graph-set owner is not this dataset's unique owner",
                ));
            }
            routed.insert(route.graph.clone(), Arc::new(owner));
        }
        if routed.len() != catalog.physical().routes().count() {
            return Err(refused("dataset is missing a configured physical owner"));
        }
        let legacy = Owner::prepare_with_memory(
            catalog.physical_pin(),
            root,
            crate::schema::ROOT_GRAPH_IRI,
            legacy,
            installed_policy,
            allocation,
        )?;
        legacy.read(|store| {
            for graph in catalog.owner_graphs(crate::schema::ROOT_GRAPH_IRI)? {
                if graph != crate::schema::ROOT_GRAPH_IRI
                    && store.committed_graph_id(graph)?.is_none()
                {
                    return Err(refused("legacy logical member is absent or not committed"));
                }
            }
            Ok(())
        })?;
        let legacy_file = &catalog
            .physical()
            .legacy_participant()
            .ok_or_else(|| refused("explicit legacy participant required"))?
            .file_id;
        let legacy_path = root.join(format!("{legacy_file}.db"));
        // ONE composition connection until the memory plan accounts for more
        // (follow-up): it is counted beside the legacy readers it reads.
        let composition = crate::store::composition::CompositionPool::new(
            legacy_path
                .to_str()
                .ok_or_else(|| refused("legacy path is not UTF-8"))?,
            1,
            catalog.physical().budget().max_owners,
        )?;
        Ok(Self {
            catalog,
            legacy,
            routed,
            root: root.to_path_buf(),
            composition,
        })
    }

    /// Phase 2 read (seam A): like [`Self::read`], plus one composition
    /// connection that attaches exactly the selected routed files read-only
    /// and begins its snapshot while routed commit fences are held. ROOT uses
    /// its last committed WAL snapshot; matching its captured coordinate proves
    /// the same strict cut without borrowing the legacy writer mutex.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read_attached<T>(
        &self,
        graphs: &[&str],
        deadline: Instant,
        query: impl FnOnce(&[CapturedRead<'_>], crate::store::composition::Checkout) -> Result<T>,
    ) -> Result<T> {
        let checkout = std::cell::RefCell::new(Some(self.composition.checkout()?));
        self.read_inner(
            graphs,
            deadline,
            true,
            |physical| {
                // R1: prove disjoint term spaces BEFORE anything is attached.
                crate::store::composition::check_term_spaces(physical)?;
                let mounts = physical
                    .iter()
                    .filter(|read| !read.legacy)
                    .enumerate()
                    .map(|(i, read)| crate::store::composition::Mount {
                        store_id: read.route.store_id.clone(),
                        alias: format!("set{i}"),
                        path: self
                            .root
                            .join(format!("{}.db", read.route.file_id))
                            .to_string_lossy()
                            .into_owned(),
                    })
                    .collect::<Vec<_>>();
                let mut checkout = checkout.borrow_mut();
                let checkout = checkout
                    .as_mut()
                    .ok_or_else(|| refused("composition checkout missing"))?;
                checkout.begin(&mounts)?;
                checkout.verify_legacy_cut(physical)
            },
            |selected| {
                let checkout = checkout
                    .borrow_mut()
                    .take()
                    .ok_or_else(|| refused("composition checkout missing"))?;
                query(selected, checkout)
            },
        )
    }

    /// Capture once per selected physical owner, then expose ONLY the selected
    /// logical members from those same snapshots. Admission permits and dataset
    /// grants remain the evaluator's responsibility. No partial/vector fallback.
    pub fn read<T>(
        &self,
        graphs: &[&str],
        deadline: Instant,
        query: impl FnOnce(&[CapturedRead<'_>]) -> Result<T>,
    ) -> Result<T> {
        self.read_inner(graphs, deadline, false, |_| Ok(()), query)
    }

    /// Check durable membership and generations in one legacy WAL snapshot.
    /// Do not wait for the legacy writer to answer an owner challenge.
    #[cfg(feature = "server")]
    pub fn verify_replication_fence(&self) -> Result<()> {
        self.legacy
            .read(|legacy| GraphSetRouter::verify_fence(&self.catalog, legacy))
    }

    /// Subscribe before polling. Hints include recovery and failed writes.
    #[cfg(feature = "server")]
    pub fn publication_hints(&self, canonical: &str) -> Option<tokio::sync::watch::Receiver<()>> {
        Some(self.routed.get(canonical)?.owner.publications.subscribe())
    }

    /// The one routed owner that holds every graph of `graphs`.
    fn routed_owner(&self, graphs: &[&str]) -> Result<&Route> {
        let plans = self.catalog.plan_read(graphs)?;
        match plans.as_slice() {
            [plan] if plan.owner.graph != crate::schema::ROOT_GRAPH_IRI => Ok(plan.owner),
            _ => Err(refused("expected one routed owner")),
        }
    }

    /// A single routed owner's publication cut without an attached view.
    /// The caller must limit all history reads to the published transaction.
    pub fn read_published<T>(
        &self,
        graphs: &[&str],
        deadline: Instant,
        query: impl FnOnce(&CapturedRead<'_>) -> Result<T>,
    ) -> Result<T> {
        self.read_published_with(graphs, deadline, |_| Ok(()), query)
    }

    /// [`Self::read_published`], with `under_fence` run on every capture
    /// attempt while the owner's commits are fenced.
    fn read_published_with<T>(
        &self,
        graphs: &[&str],
        deadline: Instant,
        mut under_fence: impl FnMut(&CapturedRead<'_>) -> Result<()>,
        query: impl FnOnce(&CapturedRead<'_>) -> Result<T>,
    ) -> Result<T> {
        self.routed_owner(graphs)?;
        // A publication can coincide with a challenge. Retry only a busy
        // capture, never a callback which may already have advanced a session.
        let mut query = Some(query);
        loop {
            let result = self.read_inner(
                graphs,
                deadline,
                true,
                |reads| under_fence(&reads[0]),
                |reads| {
                    let run = query
                        .take()
                        .ok_or_else(|| refused("owner callback already consumed"))?;
                    run(&reads[0])
                },
            );
            if query.is_none()
                || Instant::now() >= deadline
                || !result
                    .as_ref()
                    .err()
                    .is_some_and(crate::error::capture_contention::is_transient)
            {
                return result;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A private snapshot of the one routed owner that holds `graphs`, for a
    /// read too long to keep one of that owner's pooled readers. It is opened
    /// on its own read-only connection and begins while the owner's commits are
    /// fenced, so it is exactly the captured publication cut. The caller counts
    /// the connection against the service allocation it passes, and limits all
    /// reads to [`OwnerSnapshot::published_tx`].
    pub fn snapshot_published(
        &self,
        graphs: &[&str],
        deadline: Instant,
        allocation: crate::memory_budget::MemoryAllocation,
    ) -> Result<OwnerSnapshot> {
        let route = self.routed_owner(graphs)?;
        let path = self.root.join(format!("{}.db", route.file_id));
        let path = path
            .to_str()
            .ok_or_else(|| refused("owner path is not UTF-8"))?;
        let mut snapshot = None;
        self.read_published_with(
            graphs,
            deadline,
            |read| {
                snapshot = Some(OwnerSnapshot::begin(path, read, allocation)?);
                Ok(())
            },
            |_| Ok(()),
        )?;
        snapshot.ok_or_else(|| refused("owner snapshot was not captured"))
    }

    fn read_inner<T>(
        &self,
        graphs: &[&str],
        deadline: Instant,
        cut: bool,
        under_fence: impl FnOnce(&[CapturedRead<'_>]) -> Result<()>,
        query: impl FnOnce(&[CapturedRead<'_>]) -> Result<T>,
    ) -> Result<T> {
        let plans = self.catalog.plan_read(graphs)?;
        let owners = plans
            .iter()
            .map(|plan| {
                if plan.owner.graph == crate::schema::ROOT_GRAPH_IRI {
                    Ok(&self.legacy)
                } else {
                    self.routed
                        .get(&plan.owner.graph)
                        .map(|owner| &owner.owner)
                        .ok_or_else(|| refused("configured dataset owner unavailable"))
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let routes = plans
            .iter()
            .flat_map(|plan| plan.graphs.iter())
            .map(|graph| {
                self.catalog
                    .logical_route(graph)
                    .ok_or_else(|| refused("logical graph left pinned dataset"))
            })
            .collect::<Result<Vec<_>>>()?;
        Owner::read_strict_inner(&owners, deadline, cut, under_fence, |physical| {
            let mut selected = Vec::with_capacity(routes.len());
            for route in &routes {
                let source = physical
                    .iter()
                    .find(|read| read.route.store_id == route.store_id)
                    .ok_or_else(|| refused("logical member has no captured physical owner"))?;
                selected.push(CapturedRead {
                    route,
                    catalog_revision: source.catalog_revision,
                    local_tx: source.local_tx,
                    published_tx: source.published_tx,
                    store: source.store,
                    legacy: source.legacy,
                });
            }
            query(&selected)
        })
    }
}

#[cfg(test)]
impl GraphSetDataset {
    pub(crate) fn composition_idle(&self) -> usize {
        self.composition.idle_len()
    }

    pub(crate) fn composition_checkout(&self) -> Result<crate::store::composition::Checkout> {
        self.composition.checkout()
    }

    pub(crate) fn set_composition_attach_limit_for_test(&mut self, limit: usize) {
        self.composition = crate::store::composition::CompositionPool::new(
            &self.composition.legacy_path_for_test(),
            1,
            limit,
        )
        .unwrap();
    }
}

#[cfg(test)]
#[path = "graph_owner_set_read_tests.rs"]
mod tests;
