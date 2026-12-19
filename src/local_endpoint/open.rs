//! Activate one manifest generation: open and verify every owner file.
use std::collections::{BTreeMap, BTreeSet};

use parking_lot::{Mutex, RwLock};

use super::manifest::{LocalManifest, LocalSet, SetKind};
use crate::graph_catalog::GraphSetCatalog;
use crate::{Error, Result, Store};

/// The obligation token a standalone member must carry before admission.
pub(crate) const NO_EXPORT: &str = "no-export";

/// One activated local endpoint generation.
pub struct LocalEndpoint {
    pub(crate) manifest: LocalManifest,
    pub(crate) catalog: GraphSetCatalog,
    /// The single writer of each bound or standalone set, by set id.
    pub(crate) writers: BTreeMap<String, Mutex<Store>>,
    /// The local term space of every owner file, by set id.
    pub(crate) spaces: BTreeMap<String, i64>,
    /// Each principal's composition writer, which only refreshes registration.
    pub(crate) compositions: Mutex<BTreeMap<String, Store>>,
    /// Revocations recorded against this generation.
    pub(crate) fence: RwLock<super::fence::Fence>,
    /// Relay watermark arrival lag.
    pub(crate) lag: super::lag::RelayLag,
}

fn refused(message: &str) -> Error {
    Error::PolicyDenied(format!("local endpoint: {message}"))
}

impl LocalEndpoint {
    /// Validate `manifest`, then open every owner file and verify it before
    /// publishing the generation. A missing file, a store identity or epoch
    /// that differs from the manifest, an unregistered member, a missing
    /// no-export pin on a standalone member or two files sharing a term space
    /// refuses the whole generation. Beyond each writer's ordinary open, only
    /// the keyword index of an owned writable set is activated here.
    ///
    /// # Errors
    /// [`Error::PolicyDenied`] naming the first violated invariant.
    pub fn open(manifest: LocalManifest) -> Result<Self> {
        let catalog = manifest.validate()?;
        if !manifest.state_dir.is_dir() {
            return Err(refused("state_dir must be an existing directory"));
        }
        let mut writers = BTreeMap::new();
        let mut spaces = BTreeMap::new();
        let mut claimed = BTreeSet::new();
        for set in &manifest.sets {
            let mut store = open_owner(set)?;
            if let Some(base_ns) = &manifest.base_ns {
                store.set_base_ns(base_ns.clone());
            }
            let space = store.local_term_space()?;
            if !claimed.insert(space) {
                return Err(refused("two owner files share one term space"));
            }
            spaces.insert(set.id.clone(), space);
            if set.kind != SetKind::Relay {
                writers.insert(set.id.clone(), Mutex::new(store));
            }
        }
        Ok(Self {
            manifest,
            catalog,
            writers,
            spaces,
            compositions: Mutex::new(BTreeMap::new()),
            fence: RwLock::default(),
            lag: super::lag::RelayLag::default(),
        })
    }

    /// The validated manifest of this generation.
    #[must_use]
    pub fn manifest(&self) -> &LocalManifest {
        &self.manifest
    }

    /// The graph-set catalog this generation admitted.
    #[must_use]
    pub fn catalog(&self) -> &GraphSetCatalog {
        &self.catalog
    }
}

fn open_owner(set: &LocalSet) -> Result<Store> {
    if !set.path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(refused("an owner file is missing or not a regular file"));
    }
    let path = set.path.to_string_lossy();
    let mut store = match set.kind {
        SetKind::Relay => Store::open_read_only(&path)?,
        SetKind::BoundMini | SetKind::Standalone => Store::open(&path)?,
    };
    verify_owner(&store, set, "main")?;
    if set.kind == SetKind::Relay {
        return Ok(store);
    }
    // Local keyword reads require a complete, trigger-maintained index on the
    // writer this endpoint owns, so a draft is searchable after its commit.
    keyword_only(&mut store);
    store.initialize_lexical_index()?;
    while !store.backfill_lexical_batch(10_000)?.complete {}
    for graph in &set.members {
        let registered = match store.lookup(graph)? {
            Some(g) => store.graph_class(g)?.as_deref() == Some("committed"),
            None => false,
        };
        if !registered {
            return Err(refused("a writable member is not a registered graph"));
        }
        if set.kind == SetKind::Standalone && !no_export(&store, graph)? {
            return Err(refused(
                "a standalone member lacks its no-export policy pin",
            ));
        }
    }
    Ok(store)
}

/// Re-verify every standalone member's no-export pin. A missing or changed
/// policy closes the route: callers refuse with `no_export`.
pub(crate) fn standalone_pinned(set: &LocalSet, store: &Store) -> bool {
    set.kind != SetKind::Standalone
        || set
            .members
            .iter()
            .all(|graph| no_export(store, graph).unwrap_or(false))
}

/// Local keyword search runs on one connection over one owner file: the
/// scoped index on, the shared parallel copy off.
pub(crate) fn keyword_only(store: &mut Store) {
    let config = store.search_config_mut();
    config.keyword = true;
    config.parallel = false;
}

/// Whether `graph` carries `quipu:policyClass "no-export"` in this store.
pub(crate) fn no_export(store: &Store, graph: &str) -> Result<bool> {
    Ok(store
        .label_of(graph)?
        .policy
        .value
        .is_some_and(|p| p.contains(NO_EXPORT)))
}

/// SQLite resolves symlinks when opening a file. Check the configured path
/// as well as the VFS descriptor so a retargeted parent cannot hide a swap.
pub(super) fn verify_writer_path(store: &Store, set: &LocalSet) -> Result<()> {
    let live = set
        .path
        .canonicalize()
        .map_err(|_| refused("owner path unavailable"))?;
    if store.conn.path().map(std::path::Path::new) != Some(live.as_path())
        || !Store::main_file_unchanged(&store.conn)
    {
        return Err(refused("owner file moved or cannot be verified"));
    }
    Ok(())
}

/// Check the actual SQLite handle, including an attached owner, on the caller's snapshot.
pub(super) fn verify_owner(store: &Store, set: &LocalSet, schema: &str) -> Result<()> {
    if schema != "main" {
        crate::store::attach::validate_alias(schema)?;
    }
    let matches: bool = store.conn.query_row(
        &format!(
            "SELECT i.store_id = ?1 AND e.epoch = ?2 FROM {schema}.store_identity i
                  CROSS JOIN {schema}.log_epoch e WHERE i.id = 1 AND e.id = 1"
        ),
        [&set.store_id, &set.log_epoch],
        |row| row.get(0),
    )?;
    if !matches {
        return Err(refused(
            "an owner's store identity or epoch differs from the manifest",
        ));
    }
    Ok(())
}
