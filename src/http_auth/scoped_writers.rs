use super::BearerPolicy;

impl BearerPolicy {
    /// Whether any predicate grant depends on this graph for subject types.
    pub fn uses_class_graph(&self, graph: &str) -> bool {
        self.scoped_writers.uses_class_graph(graph)
    }

    /// Install a separate, fail-closed writer registry after all privileged
    /// registries are installed. Credential ids AND verifiers must be disjoint.
    pub fn with_scoped_writers(
        mut self,
        registry: crate::crew_credentials::CredentialRegistry,
    ) -> Result<Self, &'static str> {
        let collision = self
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
            || self.overlaps_replication(&registry)
            || collision
        {
            return Err("scoped writer credentials must be nonempty and distinct");
        }
        self.scoped_writers = registry;
        Ok(self)
    }

    /// Return the authenticated principal and its exclusive predicate grant.
    #[must_use]
    pub fn predicate_cas(
        &self,
        header: Option<&str>,
    ) -> Option<(
        crate::crew_credentials::CrewPrincipal,
        &crate::crew_credentials::PredicateGrant,
    )> {
        let principal = self.scoped_writers.authenticate(header)?;
        let grant = self
            .scoped_writers
            .predicate_grant(&principal.credential_id)?;
        Some((principal, grant))
    }

    /// Authentication only; a successful lookup supplies NO graph grant.
    #[must_use]
    pub fn scoped_writer_principal(
        &self,
        header: Option<&str>,
    ) -> Option<crate::crew_credentials::CrewPrincipal> {
        self.scoped_writers.authenticate(header)
    }
}
