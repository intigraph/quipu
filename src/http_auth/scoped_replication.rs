//! Binds a dedicated scoped-replication registry to a live owner graph policy.
//!
//! The scoped registry is separate from the legacy (unscoped) replication
//! registry. Both may be installed together only when they share no
//! credential identifier, verifier or principal, so every replication bearer
//! authenticates against exactly one of them.

use super::BearerPolicy;
use crate::crew_credentials::{CredentialRegistry, CrewPrincipal};

#[derive(Clone)]
pub(super) struct Scope {
    profile: crate::read_authorization::profile::ScopedReplicationConfig,
    shapes: bool,
}

impl BearerPolicy {
    /// A separate verifier registry grants only the full-store replication
    /// transport. These credentials are never looked up by graph-write auth.
    ///
    /// # Errors
    /// An empty registry or any credential shared with ordinary writer authority.
    pub fn with_replication_only(
        mut self,
        registry: CredentialRegistry,
    ) -> Result<Self, &'static str> {
        let shared_collision = self.current.as_ref().is_some_and(|token| {
            registry
                .authenticate(Some(&format!("Bearer {token}")))
                .is_some()
        }) || self.previous.as_ref().is_some_and(|previous| {
            registry
                .authenticate(Some(&format!("Bearer {}", previous.token)))
                .is_some()
        });
        if registry.is_empty()
            || registry.overlaps(&self.named)
            || registry.overlaps(&self.scoped_writers)
            || registry.overlaps(&self.scoped_replicators)
            || shared_collision
        {
            return Err("replication credentials must be nonempty and distinct from writers");
        }
        self.replication_only = registry;
        Ok(self)
    }

    /// Bind a dedicated scoped registry to a live owner policy.
    ///
    /// # Errors
    /// An empty registry, or any credential or principal shared with a writer,
    /// the shared bearers or the legacy replication registry.
    pub fn with_scoped_replication(
        mut self,
        profile: crate::read_authorization::profile::ScopedReplicationConfig,
        registry: CredentialRegistry,
    ) -> Result<Self, &'static str> {
        let shared = self
            .current
            .iter()
            .chain(self.previous.iter().map(|p| &p.token))
            .any(|token| {
                registry
                    .authenticate(Some(&format!("Bearer {token}")))
                    .is_some()
            });
        if registry.is_empty()
            || registry.overlaps(&self.named)
            || registry.overlaps(&self.scoped_writers)
            || registry.overlaps(&self.attest_gateways)
            || registry.overlaps(&self.replication_only)
            || registry.shared_principal(&self.replication_only).is_some()
            || shared
        {
            return Err("scoped replication credentials must be nonempty and distinct");
        }
        self.scoped_replication = Some(std::sync::Arc::new(Scope {
            profile,
            shapes: false,
        }));
        self.scoped_replicators = registry;
        Ok(self)
    }

    /// The verifier snapshot is pinned until restart. A changed file can only deny.
    pub fn scoped_replication(
        &self,
    ) -> Option<(
        &crate::read_authorization::profile::ScopedReplicationConfig,
        &CredentialRegistry,
    )> {
        self.scoped_replication
            .as_deref()
            .map(|scope| (&scope.profile, &self.scoped_replicators))
    }

    /// Look up only the scoped replication registry. A legacy replication
    /// bearer never matches here, so it can never reach the scoped grants.
    #[must_use]
    pub fn scoped_replication_principal(&self, header: Option<&str>) -> Option<CrewPrincipal> {
        self.scoped_replication.as_ref()?;
        self.scoped_replicators.authenticate(header)
    }

    /// Whether `registry` shares a credential with either replication registry.
    pub(super) fn overlaps_replication(&self, registry: &CredentialRegistry) -> bool {
        registry.overlaps(&self.replication_only) || registry.overlaps(&self.scoped_replicators)
    }

    /// Grant global shape history to all followers of the currently bound profile.
    /// Binding a new profile resets this permission.
    pub fn with_scoped_shapes(mut self) -> Self {
        if let Some(scope) = &mut self.scoped_replication {
            std::sync::Arc::make_mut(scope).shapes = true;
        }
        self
    }

    /// Whether the bound replication profile permits global shape history.
    pub fn allows_scoped_shapes(&self) -> bool {
        self.scoped_replication
            .as_ref()
            .is_some_and(|scope| scope.shapes)
    }
}
