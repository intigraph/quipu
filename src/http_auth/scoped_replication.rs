//! Binds the replication-only registry to a live owner graph policy.

use super::BearerPolicy;
use crate::read_authorization::profile::ScopedReplicationConfig;

#[derive(Clone)]
pub(super) struct Scope {
    profile: ScopedReplicationConfig,
    shapes: bool,
}

impl BearerPolicy {
    /// Bind the dedicated registry to a live owner policy.
    pub fn with_scoped_replication(mut self, profile: ScopedReplicationConfig) -> Self {
        self.scoped_replication = Some(std::sync::Arc::new(Scope {
            profile,
            shapes: false,
        }));
        self
    }

    /// Grant global shape history to all followers of the currently bound profile.
    /// Binding a new profile resets this permission.
    pub fn with_scoped_shapes(mut self) -> Self {
        if let Some(scope) = &mut self.scoped_replication {
            std::sync::Arc::make_mut(scope).shapes = true;
        }
        self
    }

    /// The verifier snapshot is pinned until restart. A changed file can only deny.
    pub fn scoped_replication(
        &self,
    ) -> Option<(
        &ScopedReplicationConfig,
        &crate::crew_credentials::CredentialRegistry,
    )> {
        self.scoped_replication
            .as_deref()
            .map(|scope| (&scope.profile, &self.replication_only))
    }

    /// Whether the bound replication profile permits global shape history.
    pub fn allows_scoped_shapes(&self) -> bool {
        self.scoped_replication
            .as_ref()
            .is_some_and(|scope| scope.shapes)
    }
}
