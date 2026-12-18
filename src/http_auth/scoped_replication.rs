//! Binds the replication-only registry to a live owner graph policy.

use super::BearerPolicy;

impl BearerPolicy {
    /// Bind the dedicated registry to a live owner policy.
    pub fn with_scoped_replication(
        mut self,
        profile: crate::read_authorization::profile::ScopedReplicationConfig,
    ) -> Self {
        self.scoped_replication = Some(std::sync::Arc::new(profile));
        self
    }

    /// The verifier snapshot is pinned until restart. A changed file can only deny.
    pub fn scoped_replication(
        &self,
    ) -> Option<(
        &crate::read_authorization::profile::ScopedReplicationConfig,
        &crate::crew_credentials::CredentialRegistry,
    )> {
        self.scoped_replication
            .as_deref()
            .map(|profile| (profile, &self.replication_only))
    }
}
