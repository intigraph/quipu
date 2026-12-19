//! The local manifest: one validated generation of graph sets and grants.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;

use crate::graph_catalog::{Budget, GraphSet, GraphSetCatalog, Route};
use crate::{Error, Result};

/// What a graph set is for. Exactly one kind per set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetKind {
    /// The shared read relay: replicated by its own applier, never written here.
    Relay,
    /// A lead's writable mini bound to home: local proposals only.
    BoundMini,
    /// A no-export private set with no home: admits every validated class.
    Standalone,
}

/// Where an operation class on a relay or bound mini is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// Commit through the set's own writer.
    Local,
    /// Refuse with `home_required`; publication is a separate home request.
    HomeRequired,
}

/// A grant's access mode on one exact graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantMode {
    /// Read only.
    Read,
    /// Read and write.
    Write,
}

/// One graph set: one physical file with one writer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSet {
    /// Opaque file identifier; also the composition alias suffix.
    pub id: String,
    /// The set's kind.
    pub kind: SetKind,
    /// Database path, provisioned by the host supervisor. Never derived.
    pub path: PathBuf,
    /// Expected durable store identity, checked on open.
    pub store_id: String,
    /// Expected change-log epoch, checked on open.
    pub log_epoch: String,
    /// Owner policy revision pin.
    pub policy: String,
    /// Explicit non-ROOT member graph IRIs.
    pub members: Vec<String>,
    /// Read-only links to relay members (bound minis only).
    #[serde(default)]
    pub references: Vec<String>,
    /// The upstream store a relay follows (relay only).
    #[serde(default)]
    pub upstream_store_id: Option<String>,
    /// Expected upstream history, independent of the relay file's own epoch.
    #[serde(default)]
    pub upstream_log_epoch: Option<String>,
    /// Closed operation-class table (relay and bound mini only).
    #[serde(default)]
    pub actions: Option<BTreeMap<String, Disposition>>,
}

/// One principal's access to one exact graph.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalGrant {
    /// Local principal name.
    pub principal: String,
    /// Exact member graph IRI.
    pub graph: String,
    /// Access mode.
    pub mode: GrantMode,
}

/// One activated generation. Validate the whole manifest before any file opens.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalManifest {
    /// Monotone generation, also the catalog revision.
    pub generation: u64,
    /// Owner-only directory for per-principal composition files.
    pub state_dir: PathBuf,
    /// Every graph set on this host.
    pub sets: Vec<LocalSet>,
    /// Principal grants. No grant means the graph is invisible.
    pub grants: Vec<LocalGrant>,
    /// The namespace episode writes mint names under on every writable set.
    /// Absent, an episode that mints names is refused as it is natively.
    #[serde(default)]
    pub base_ns: Option<String>,
}

/// The upper bound on logical members across one generation.
const MAX_GRAPHS: usize = 4096;

fn refused(message: &str) -> Error {
    Error::PolicyDenied(format!("local endpoint manifest: {message}"))
}

impl LocalManifest {
    /// Parse a manifest from JSON and validate it.
    ///
    /// # Errors
    /// Malformed JSON or any [`LocalManifest::validate`] refusal.
    pub fn from_json(text: &str) -> Result<(Self, GraphSetCatalog)> {
        let manifest: Self =
            serde_json::from_str(text).map_err(|e| refused(&format!("malformed manifest: {e}")))?;
        let catalog = manifest.validate()?;
        Ok((manifest, catalog))
    }

    /// Validate membership, kinds, action tables and grants, and admit every
    /// set through the graph-set catalog's exact membership checks. Any
    /// refusal refuses the whole generation.
    ///
    /// # Errors
    /// [`Error::PolicyDenied`] naming the first violated invariant.
    pub fn validate(&self) -> Result<GraphSetCatalog> {
        if self.generation == 0 {
            return Err(refused("generation must be positive"));
        }
        if self.sets.is_empty() {
            return Err(refused("at least one graph set is required"));
        }
        if let Some(base_ns) = &self.base_ns {
            crate::namespace::require_base_ns(base_ns)
                .map_err(|_| refused("base_ns must be an absolute IRI ending in '/' or '#'"))?;
        }
        if self
            .sets
            .iter()
            .filter(|s| s.kind == SetKind::Relay)
            .count()
            > 1
        {
            return Err(refused("at most one relay set per host"));
        }
        let relay_members: BTreeSet<&str> = self
            .sets
            .iter()
            .filter(|s| s.kind == SetKind::Relay)
            .flat_map(|s| s.members.iter().map(String::as_str))
            .collect();
        for set in &self.sets {
            set.validate(&relay_members)?;
        }
        let catalog = self.catalog()?;
        let mut seen = BTreeSet::new();
        for grant in &self.grants {
            if grant.principal.is_empty() {
                return Err(refused("grant principal is empty"));
            }
            let Some(set) = self.set_of(&grant.graph) else {
                return Err(refused("grant names a graph outside every set"));
            };
            if set.kind == SetKind::Relay && grant.mode == GrantMode::Write {
                return Err(refused("a relay member cannot be granted write"));
            }
            if !seen.insert((grant.principal.as_str(), grant.graph.as_str())) {
                return Err(refused("conflicting grants for one principal and graph"));
            }
        }
        Ok(catalog)
    }

    /// Admit every set as one graph-set owner. The catalog refuses duplicate
    /// membership, ROOT, non-IRI members and two routes to one file or store.
    fn catalog(&self) -> Result<GraphSetCatalog> {
        let sets = self
            .sets
            .iter()
            .map(|set| GraphSet {
                owner: Route {
                    graph: set.members.iter().min().cloned().unwrap_or_default(),
                    file_id: set.id.clone(),
                    store_id: set.store_id.clone(),
                    log_epoch: set.log_epoch.clone(),
                    generation: self.generation,
                    policy: set.policy.clone(),
                },
                graphs: set.members.clone(),
            })
            .collect();
        let n = self.sets.len();
        let budget = Budget {
            max_owners: n,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: n,
            max_connections: n * 3,
        };
        GraphSetCatalog::new(
            self.generation,
            "urn:quipu:local-endpoint:no-legacy",
            sets,
            budget,
            MAX_GRAPHS,
        )
    }

    /// The set owning `graph`, if any.
    pub(crate) fn set_of(&self, graph: &str) -> Option<&LocalSet> {
        self.sets
            .iter()
            .find(|s| s.members.iter().any(|m| m == graph))
    }

    /// The principal's grant mode on `graph`, if any.
    pub(crate) fn grant(&self, principal: &str, graph: &str) -> Option<GrantMode> {
        self.grants
            .iter()
            .find(|g| g.principal == principal && g.graph == graph)
            .map(|g| g.mode)
    }

    /// Every graph the principal may read, in canonical order.
    pub(crate) fn readable(&self, principal: &str) -> Vec<String> {
        let graphs: BTreeSet<&str> = self
            .grants
            .iter()
            .filter(|g| g.principal == principal)
            .map(|g| g.graph.as_str())
            .collect();
        graphs.into_iter().map(str::to_owned).collect()
    }

    /// True when the principal holds at least one grant.
    pub(crate) fn knows(&self, principal: &str) -> bool {
        self.grants.iter().any(|g| g.principal == principal)
    }
}

impl LocalSet {
    fn validate(&self, relay_members: &BTreeSet<&str>) -> Result<()> {
        if self.members.is_empty() {
            return Err(refused("a set must name its members"));
        }
        if crate::store::attach::validate_alias(&format!("s_{}", self.id)).is_err() {
            return Err(refused("set id must match ^[a-z0-9_]+$"));
        }
        match self.kind {
            SetKind::Standalone => {
                if self.actions.is_some() {
                    return Err(refused("a standalone set takes no action table"));
                }
                if !self.references.is_empty()
                    || self.upstream_store_id.is_some()
                    || self.upstream_log_epoch.is_some()
                {
                    return Err(refused(
                        "a standalone set has no home binding or references",
                    ));
                }
            }
            SetKind::Relay => {
                if !self.references.is_empty() {
                    return Err(refused("a relay set has no references"));
                }
                if self.upstream_store_id.as_deref().is_none_or(str::is_empty) {
                    return Err(refused("a relay set requires its upstream store identity"));
                }
                if self
                    .upstream_log_epoch
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(refused("a relay set requires its upstream log epoch"));
                }
            }
            SetKind::BoundMini => {
                if self.upstream_store_id.is_some() || self.upstream_log_epoch.is_some() {
                    return Err(refused("only a relay names an upstream store"));
                }
                let mut seen = BTreeSet::new();
                for reference in &self.references {
                    if !relay_members.contains(reference.as_str()) || !seen.insert(reference) {
                        return Err(refused(
                            "a reference must name a distinct admitted relay member",
                        ));
                    }
                }
            }
        }
        for class in self.actions.iter().flat_map(BTreeMap::keys) {
            if class != super::UNTYPED_ACTION && oxrdf::NamedNode::new(class.as_str()).is_err() {
                return Err(refused("an action class must be an absolute IRI"));
            }
        }
        Ok(())
    }

    /// The composition alias for this set.
    pub(crate) fn alias(&self) -> String {
        format!("s_{}", self.id)
    }
}
