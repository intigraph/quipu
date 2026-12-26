//! Trusted process-local owner bindings. Never resolve a path from request data.
use super::Failure;
use quipu::{
    Store,
    graph_catalog::{GraphSetCatalog, Route},
    store::graph_owner::GraphSetOwner,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    owners: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Configuration {
    pub kind: String,
    #[serde(default = "default_base_row_budget")]
    pub base_row_budget: usize,
    pub catalog_file: PathBuf,
    pub root: PathBuf,
    pub graph: String,
    pub mini_directory: PathBuf,
    pub installed_policy: String,
    pub catalog_revision: u64,
    pub owner_generation: u64,
    pub policy: quipu::QuipuConfig,
    pub actor: Option<String>,
    #[cfg(feature = "remote")]
    pub promotion: Option<super::promote::Binding>,
    pub enrolled: Option<quipu::config::GraphSetsConfig>,
}

fn default_base_row_budget() -> usize {
    quipu::store::graph_owner::mini_fork::DEFAULT_BASE_ROW_BUDGET
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum OwnerConfiguration {
    #[cfg(feature = "remote")]
    Remote(super::promote::Remote),
    Bound(Box<Configuration>),
    Unbound(UnboundConfiguration),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UnboundConfiguration {
    #[serde(default)]
    pub additional_writable: Vec<String>,
    pub graph: String,
    pub mini_directory: PathBuf,
}

pub(super) fn protected(path: &Path, bound: u64) -> Result<Vec<u8>, Failure> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Failure::configuration())?;
    let meta = file.metadata().map_err(|_| Failure::configuration())?;
    if !meta.is_file() {
        return Err(Failure::configuration());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(Failure::configuration());
        }
    }
    let mut bytes = Vec::new();
    file.take(bound + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::configuration())?;
    if bytes.len() as u64 > bound {
        return Err(Failure::configuration());
    }
    Ok(bytes)
}

impl OwnerConfiguration {
    pub fn load(owner: &str) -> Result<Self, Failure> {
        let path = std::env::var_os("QUIPU_MINI_OWNERS").ok_or_else(Failure::configuration)?;
        let mut file: File = serde_json::from_slice(&protected(Path::new(&path), 256 * 1024)?)
            .map_err(|_| Failure::configuration())?;
        if file.version != 1 {
            return Err(Failure::configuration());
        }
        let value = file
            .owners
            .remove(owner)
            .ok_or_else(Failure::configuration)?;
        let selected: Self = serde_json::from_value(value).map_err(|_| Failure::configuration())?;
        match &selected {
            Self::Bound(c) => c.validate()?,
            #[cfg(feature = "remote")]
            Self::Remote(c) => Self::validate_directory(&c.mini_directory, &c.graph)?,
            Self::Unbound(c) => {
                Self::validate_directory(&c.mini_directory, &c.graph)?;
                let mut names = std::collections::BTreeSet::from([&c.graph]);
                if c.additional_writable.len() >= 256
                    || c.additional_writable.iter().any(|name| {
                        oxrdf::NamedNode::new(name.as_str()).is_err() || !names.insert(name)
                    })
                {
                    return Err(Failure::configuration());
                }
            }
        }
        Ok(selected)
    }

    fn validate_directory(directory: &Path, graph: &str) -> Result<(), Failure> {
        if directory.canonicalize().ok().as_deref() != Some(directory)
            || oxrdf::NamedNode::new(graph).is_err()
        {
            return Err(Failure::configuration());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta =
                std::fs::symlink_metadata(directory).map_err(|_| Failure::configuration())?;
            if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
                return Err(Failure::configuration());
            }
        }
        Ok(())
    }
}

impl Configuration {
    pub fn validate(&self) -> Result<(), Failure> {
        if !self.policy.attachments.is_empty() {
            return Err(Failure::new(26, "unsupported-owner-composition"));
        }
        if self.policy.embedding.model_path.is_some()
            || self.policy.embedding.tokenizer_path.is_some()
        {
            return Err(Failure::new(64, "unsupported-owner-embedding-profile"));
        }
        if !["legacy", "enrolled"].contains(&self.kind.as_str())
            || self.root.canonicalize().ok().as_ref() != Some(&self.root)
            || self.mini_directory.canonicalize().ok().as_ref() != Some(&self.mini_directory)
            || !self.catalog_file.is_absolute()
            || self.installed_policy.is_empty()
            || (self.kind == "enrolled") != self.enrolled.is_some()
        {
            return Err(Failure::configuration());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&self.root, &self.mini_directory] {
                let meta = std::fs::symlink_metadata(path).map_err(|_| Failure::configuration())?;
                if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
                    return Err(Failure::configuration());
                }
            }
        }
        Ok(())
    }

    pub fn catalog(&self) -> Result<Arc<GraphSetCatalog>, Failure> {
        let catalog = GraphSetCatalog::load_file(&self.catalog_file).map_err(Failure::native)?;
        let selection = catalog.plan_read(&[&self.graph]).map_err(Failure::native)?;
        let route = selection[0].owner;
        if catalog.physical().revision() != self.catalog_revision
            || route.generation != self.owner_generation
        {
            return Err(Failure::new(29, "stale-owner-binding"));
        }
        if route.policy != self.installed_policy
            || (self.kind == "legacy") != (route.graph == quipu::schema::ROOT_GRAPH_IRI)
        {
            return Err(Failure::configuration());
        }
        Ok(Arc::new(catalog))
    }

    pub fn configure(&self, store: &mut Store) -> quipu::Result<()> {
        let policy = &self.policy;
        store.set_base_ns(policy.base_ns.clone());
        store.set_code_base(policy.code_base.clone());
        if let Some(path) = &policy.vocabulary_map {
            store.set_vocabulary(quipu::term_vocabulary::VocabularyMap::load(path)?);
        }
        store.resolution_config_mut().clone_from(&policy.resolution);
        store.embedding_config_mut().clone_from(&policy.embedding);
        store.labels_config_mut().clone_from(&policy.label_floors);
        store
            .import_policy_config_mut()
            .clone_from(&policy.import_policy);
        store.shacl_config_mut().clone_from(&policy.shacl);
        store.owl_config_mut().clone_from(&policy.owl);
        store.governance_config_mut().clone_from(&policy.governance);
        store.search_config_mut().clone_from(&policy.search);
        Ok(())
    }

    #[cfg(all(unix, feature = "ownership-witness-s3"))]
    pub fn enrolled_owner(&self, catalog: Arc<GraphSetCatalog>) -> Result<GraphSetOwner, Failure> {
        use quipu::store::graph_router::EnrolledPilotConfig;
        let c = self.enrolled.as_ref().ok_or_else(Failure::configuration)?;
        let selection = catalog.plan_read(&[&self.graph]).map_err(Failure::native)?;
        let graph = &selection[0].owner.graph;
        if !c.enabled
            || c.root != self.root
            || c.catalog_file != self.catalog_file
            || c.installed_policy != self.installed_policy
            || c.timeout_secs == 0
            || c.timeout_secs > 30
        {
            return Err(Failure::configuration());
        }
        let allocation = catalog
            .physical()
            .memory_allocation(
                c.memory_mib,
                catalog.physical().budget().readers_per_owner as u64 + 2,
                1,
            )
            .map_err(Failure::native)?;
        let config = EnrolledPilotConfig {
            root: c.root.clone(),
            inventory: c.inventory.clone(),
            profile: c.profile.clone(),
            endpoint: c.endpoint.clone(),
            bucket: c.bucket.clone(),
            region: c.region.clone(),
            prefix: c
                .prefixes
                .get(graph)
                .ok_or_else(Failure::configuration)?
                .clone(),
            timeout: std::time::Duration::from_secs(c.timeout_secs),
            witness_ca_der: c
                .witness_ca_file
                .as_ref()
                .map(|p| protected(p, 65536))
                .transpose()?,
            installed_policy: c.installed_policy.clone(),
            allocation,
        };
        GraphSetOwner::open_enrolled(
            catalog,
            &self.graph,
            &config,
            || {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Credentials {
                    access_key_id: String,
                    secret_access_key: String,
                }
                let bytes = protected(&c.credentials_file, 4096).map_err(|_| {
                    quipu::Error::PolicyDenied("mini credentials unavailable".into())
                })?;
                let credentials: Credentials = serde_json::from_slice(&bytes)
                    .map_err(|_| quipu::Error::PolicyDenied("mini credentials invalid".into()))?;
                Ok((credentials.access_key_id, credentials.secret_access_key))
            },
            |store| self.configure(store),
        )
        .map_err(Failure::native)
    }

    #[cfg(not(all(unix, feature = "ownership-witness-s3")))]
    #[allow(clippy::unused_self)] // Keep the same owner-bound API across feature sets.
    pub fn enrolled_owner(&self, _catalog: Arc<GraphSetCatalog>) -> Result<GraphSetOwner, Failure> {
        Err(Failure::new(64, "enrolled-owner-unavailable"))
    }
}

pub(super) fn route(catalog: &GraphSetCatalog, graph: &str) -> Result<Route, Failure> {
    Ok(catalog.plan_read(&[graph]).map_err(Failure::native)?[0]
        .owner
        .clone())
}
