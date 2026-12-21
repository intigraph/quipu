//! Revocation fences inside one generation.
//!
//! A revoked grant or a revoked set binding takes effect at the next check:
//! admission of the next request, the writer's commit check and the release
//! check after a read has been evaluated. Revocations are monotone within a
//! generation; restoring access means activating a new generation.
use std::collections::BTreeSet;

use super::LocalEndpoint;
use super::manifest::{GrantMode, LocalSet};

/// The revocations recorded against the active generation.
#[derive(Debug, Default)]
pub(crate) struct Fence {
    /// Revoked `(principal, graph)` grants.
    grants: BTreeSet<(String, String)>,
    /// Set ids whose binding is revoked: every route to them is closed.
    sets: BTreeSet<String>,
}

impl LocalEndpoint {
    /// Revoke one principal's grant on one exact graph. Returns whether a
    /// live grant was revoked. Reads and writes that have not yet passed
    /// their commit or release check are refused.
    pub fn revoke_grant(&self, principal: &str, graph: &str) -> bool {
        if self.grant(principal, graph).is_none() {
            return false;
        }
        self.fence
            .write()
            .grants
            .insert((principal.to_owned(), graph.to_owned()))
    }

    /// Revoke one set's binding, such as a lead's mini or the relay. Every
    /// grant on its members stops at the next check, and its writer admits
    /// no further commit. Returns whether the set existed and was live.
    pub fn revoke_binding(&self, set_id: &str) -> bool {
        if !self.manifest.sets.iter().any(|s| s.id == set_id) {
            return false;
        }
        self.fence.write().sets.insert(set_id.to_owned())
    }

    /// The principal's live grant mode on `graph`, after revocations.
    pub(crate) fn grant(&self, principal: &str, graph: &str) -> Option<GrantMode> {
        self.live_grant(
            &self.fence.read(),
            principal,
            self.manifest.set_of(graph)?,
            graph,
        )
    }

    pub(super) fn live_grant(
        &self,
        fence: &Fence,
        principal: &str,
        set: &LocalSet,
        graph: &str,
    ) -> Option<GrantMode> {
        let mode = self.manifest.grant(principal, graph)?;
        let revoked = fence.sets.contains(&set.id)
            || fence
                .grants
                .contains(&(principal.to_owned(), graph.to_owned()));
        (!revoked).then_some(mode)
    }

    /// Every graph the principal may still read, in canonical order.
    pub(crate) fn readable(&self, principal: &str) -> Vec<String> {
        self.manifest
            .readable(principal)
            .into_iter()
            .filter(|g| self.grant(principal, g).is_some())
            .collect()
    }

    /// The sets holding at least one member still granted to `principal`.
    pub(crate) fn principal_sets(&self, principal: &str) -> Vec<&LocalSet> {
        self.manifest
            .sets
            .iter()
            .filter(|s| s.members.iter().any(|m| self.grant(principal, m).is_some()))
            .collect()
    }

    /// True when every graph in `graphs` is still granted to `principal`.
    pub(crate) fn still_granted<'a>(
        &self,
        principal: &str,
        graphs: impl IntoIterator<Item = &'a String>,
    ) -> bool {
        graphs
            .into_iter()
            .all(|g| self.grant(principal, g).is_some())
    }
}
