//! Separate verifier namespace; never an additive general writer credential.
use super::BearerPolicy;
use crate::crew_credentials::{CredentialRegistry, CrewPrincipal};

/// Portable exact-route classification; native grants remain separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttestGatewayOperation {
    AttestChallenge,
    AttestCommit,
}
impl AttestGatewayOperation {
    #[must_use]
    pub fn for_route(method: &str, path: &str) -> Option<Self> {
        match (method, path) {
            ("POST", "/attest/challenge") => Some(Self::AttestChallenge),
            ("POST", "/attest/commit") => Some(Self::AttestCommit),
            _ => None,
        }
    }
}

impl BearerPolicy {
    /// Install LAST, after all other credential registries. Authentication
    /// grants transport only; native owner enrollment still gates the proposal.
    pub fn with_attest_gateways(
        mut self,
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
        if !self.requires_auth()
            || registry.is_empty()
            || registry.overlaps(&self.named)
            || registry.overlaps(&self.scoped_writers)
            || registry.overlaps(&self.replication_only)
            || shared
        {
            return Err("attest gateway credentials must be nonempty and distinct");
        }
        self.attest_gateways = registry;
        Ok(self)
    }

    #[must_use]
    pub fn attest_gateway_principal(&self, header: Option<&str>) -> Option<CrewPrincipal> {
        self.attest_gateways.authenticate(header)
    }
}
