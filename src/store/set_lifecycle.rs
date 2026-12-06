//! Shared offline lifecycle evidence and current-state seals.
use crate::{Error, Result};

#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
#[path = "set_lifecycle_admission.rs"]
mod admission;
#[path = "set_lifecycle_digest.rs"]
pub(crate) mod digest;
#[path = "set_lifecycle_journal.rs"]
pub(crate) mod journal;
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub use admission::{AdmissionRefusal, Admit, admit};

pub(crate) fn refused(why: impl std::fmt::Display) -> Error {
    Error::PolicyDenied(format!("graph-set lifecycle: {why}"))
}

impl super::Store {
    /// Versioned current-state seal shared by admission and reverse.
    pub fn member_current_digest(&self, graph: &str) -> Result<String> {
        digest::current_state_digest(self, graph)
    }

    pub(super) fn member_current_digest_of(
        &self,
        graph: &str,
        facts: &[super::GraphFact],
    ) -> Result<String> {
        digest::digest_facts(self, graph, facts)
    }
}
