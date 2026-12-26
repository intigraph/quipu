//! One-shot transport authority for a pinned, closed human decision pattern.
//! Authentication and admission never replace the enrolled passkey signature.
use crate::store::attested_write::Proposal;
use crate::writer_scope::{GraphInstance, denied};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod carrier;
pub mod pattern;
pub mod terms;
pub use carrier::Context;

pub use crate::http_auth::AttestGatewayOperation as Operation;

/// Full proposal fingerprint for private intent binding, NOT receipt evidence.
pub fn proposal_digest(proposal: &Proposal) -> crate::Result<String> {
    let bytes = serde_json::to_vec(proposal).map_err(|_| denied())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub version: u32,
    pub id: String,
    pub revision: u64,
    pub principal: String,
    pub credential_id: String,
    pub signer: String,
    /// Domain-separated admission policy hash, never native contentHash.
    pub proposal_sha256: String,
    #[serde(default)]
    pub pattern: Option<pattern::Pattern>,
    pub answer: GraphInstance,
    pub context: Vec<GraphInstance>,
    pub valid_from: u64,
    pub valid_until: u64,
    pub revoked: bool,
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn instance(value: &GraphInstance) -> bool {
    !value.store_id.is_empty()
        && value.store_id.len() <= 2048
        && value.graph.len() <= 2048
        && oxrdf::NamedNode::new(&value.graph).is_ok()
        && value.graph != crate::schema::ROOT_GRAPH_IRI
        && digest(&value.generation)
}

/// Default lifetime cap, preserving the original fifteen-minute policy.
pub const DEFAULT_MAX_LIFETIME_SECS: u64 = 900;
/// Maximum configurable lifetime cap (seven days).
pub const MAX_LIFETIME_SECS: u64 = 7 * 24 * 60 * 60;

impl Grant {
    pub fn validate(&self) -> crate::Result<()> {
        self.validate_with_cap(DEFAULT_MAX_LIFETIME_SECS)
    }

    /// Validate policy structure and lifetime against an owner-selected cap.
    pub fn validate_with_cap(&self, cap: u64) -> crate::Result<()> {
        let signer = crate::verdict_schemes::b64url_decode(&self.signer).map_err(|_| denied())?;
        if self.version != 1
            || !identifier(&self.id)
            || !identifier(&self.credential_id)
            || self.revision == 0
            || self.revision > i64::MAX as u64
            || self.principal.len() > 2048
            || oxrdf::NamedNode::new(&self.principal).is_err()
            || signer.is_empty()
            || signer.len() > 1024
            || !digest(&self.proposal_sha256)
            || !instance(&self.answer)
            || self.context.is_empty()
            || self.context.len() > 16
            || self.valid_from >= self.valid_until
            || self.valid_until > i64::MAX as u64
            || !(1..=MAX_LIFETIME_SECS).contains(&cap)
            || self.valid_until - self.valid_from > cap
            || self.context.iter().any(|p| {
                !instance(p) || p.store_id != self.answer.store_id || p.graph == self.answer.graph
            })
            || self.context.windows(2).any(|p| p[0].graph >= p[1].graph)
        {
            return Err(denied());
        }
        if let Some(pattern) = &self.pattern {
            if pattern.digest()? != self.proposal_sha256
                || self.valid_until > pattern.expires_at()?
            {
                return Err(denied());
            }
            let pinned: BTreeSet<_> = self.context.iter().map(|p| p.graph.as_str()).collect();
            if !pinned.contains(pattern.request.head.graph.as_str()) {
                return Err(denied());
            }
            for shape in &pattern.shapes {
                let p = &shape.prototype;
                let referenced: BTreeSet<_> = p
                    .expect
                    .iter()
                    .map(|e| e.graph.as_str())
                    .filter(|g| *g != p.graph)
                    .collect();
                if p.signer != self.signer || p.graph != self.answer.graph || referenced != pinned {
                    return Err(denied());
                }
            }
        }
        Ok(())
    }

    /// Observations come from the owner under its writer barrier, not client
    /// JSON. The native caller also checks live manifest slots and one-use state.
    pub fn check_common(
        &self,
        identity: &crate::crew_credentials::CrewPrincipal,
        actual: &BTreeMap<String, GraphInstance>,
        now: u64,
    ) -> crate::Result<()> {
        self.check_common_with_cap(identity, actual, now, DEFAULT_MAX_LIFETIME_SECS)
    }

    /// Check live identity and graph observations with the configured cap.
    pub fn check_common_with_cap(
        &self,
        identity: &crate::crew_credentials::CrewPrincipal,
        actual: &BTreeMap<String, GraphInstance>,
        now: u64,
        cap: u64,
    ) -> crate::Result<()> {
        self.validate_with_cap(cap)?;
        if let Some(pattern) = &self.pattern {
            pattern.unexpired(now)?;
        }
        if self.revoked
            || now < self.valid_from
            || now >= self.valid_until
            || identity.iri != self.principal
            || identity.credential_id != self.credential_id
            || actual.len() != self.context.len() + 1
            || actual.get(&self.answer.graph) != Some(&self.answer)
            || self.context.iter().any(|p| actual.get(&p.graph) != Some(p))
        {
            return Err(denied());
        }
        Ok(())
    }

    pub fn check(
        &self,
        identity: &crate::crew_credentials::CrewPrincipal,
        proposal: &Proposal,
        actual: &BTreeMap<String, GraphInstance>,
        now: u64,
    ) -> crate::Result<()> {
        self.check_with_cap(identity, proposal, actual, now, DEFAULT_MAX_LIFETIME_SECS)
    }

    /// Check an exact proposal under the configured lifetime policy.
    pub fn check_with_cap(
        &self,
        identity: &crate::crew_credentials::CrewPrincipal,
        proposal: &Proposal,
        actual: &BTreeMap<String, GraphInstance>,
        now: u64,
        cap: u64,
    ) -> crate::Result<()> {
        self.check_common_with_cap(identity, actual, now, cap)?;
        if proposal.signer != self.signer || proposal.graph != self.answer.graph {
            return Err(denied());
        }
        let referenced: BTreeSet<_> = proposal
            .expect
            .iter()
            .map(|e| e.graph.as_str())
            .filter(|graph| *graph != proposal.graph)
            .collect();
        let pinned: BTreeSet<_> = self.context.iter().map(|pin| pin.graph.as_str()).collect();
        if referenced != pinned {
            return Err(denied());
        }
        match &self.pattern {
            Some(pattern) => pattern.matches(proposal, now).map(|_| ()),
            None if proposal_digest(proposal)? == self.proposal_sha256 => Ok(()),
            None => Err(denied()),
        }
    }
}

#[cfg(test)]
mod tests;
