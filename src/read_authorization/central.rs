//! Central reader authority carried into a composed read, never widened
//! (aegis-n0wc.5 milestone 2, sattler ruling B, 2026-12-02).
//!
//! A central `/query` that names a routed graph reads it through the
//! composed view, which only accepts an [`AuthorizedRead`]. Owner read grants
//! are not involved: moving a graph into an owner file must neither grant nor
//! remove read access. This constructor therefore carries the authority the
//! central auth layer ALREADY decided for this request, for exactly the graphs
//! the query plan selected:
//!
//! - Only identities the central layer admits as full readers carry:
//!   `named_bearer` (crew) and `legacy_shared_bearer`. Scoped writers,
//!   attested callers and unauthenticated requests do not, although some of
//!   them may call `/query` today. Narrower than today, never wider.
//! - Expiry is the request deadline, never a policy validity window.
//! - The digest is a sentinel no [`ReadPolicy`](super::ReadPolicy) produces
//!   (policy digests are SHA-256 hex), so a central read never passes a
//!   policy recheck and a policy read never passes a central recheck.
//! - The caller rechecks after evaluation against the request's CURRENT
//!   central identity (re-authenticated by the route), before publication.
// Dormant until the central composed route is wired (aegis-n0wc.5).
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeSet;

use super::{AuthorizedRead, ReadOperation, denied};
use crate::error::Result;
use crate::transaction_auth::Identity;

/// Never a SHA-256 hex digest, so it cannot equal any policy digest.
pub(crate) const CENTRAL_READER_DIGEST: &str = "central-reader-authority:v1";

/// Central auth classes that carry full read authority into a composed read.
const CARRIED_CLASSES: [&str; 2] = ["named_bearer", "legacy_shared_bearer"];

fn carried(identity: &Identity) -> Option<(&str, &str)> {
    if !CARRIED_CLASSES.contains(&identity.auth_class.as_str()) || identity.principal.is_empty() {
        return None;
    }
    let credential = identity.credential_id.as_deref().unwrap_or("legacy-shared");
    Some((identity.principal.as_str(), credential))
}

impl AuthorizedRead {
    /// Carry the request's central reader authority for exactly `graphs`.
    /// `expiry` is the request deadline in epoch seconds.
    pub fn for_central_reader(
        identity: &Identity,
        graphs: BTreeSet<String>,
        now: u64,
        expiry: u64,
    ) -> Result<Self> {
        let (principal, credential) = carried(identity).ok_or_else(denied)?;
        if graphs.is_empty() || expiry <= now {
            return Err(denied());
        }
        Ok(Self {
            store_wide_shapes: Default::default(),
            principal: principal.to_owned(),
            credential: credential.to_owned(),
            operation: ReadOperation::Query,
            graphs,
            generation: 0,
            digest: CENTRAL_READER_DIGEST.to_owned(),
            expiry,
            authorized_at: now,
        })
    }

    /// Recheck a central read against the request's CURRENT central identity:
    /// still a carried class, the same principal and credential, unexpired.
    pub(crate) fn recheck_central(&self, current: Option<&Identity>, now: u64) -> Result<()> {
        let Some((principal, credential)) = current.and_then(carried) else {
            return Err(denied());
        };
        if self.digest != CENTRAL_READER_DIGEST
            || self.principal != principal
            || self.credential != credential
            || now >= self.expiry
            || now < self.authorized_at
        {
            return Err(denied());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "central_tests.rs"]
mod tests;
