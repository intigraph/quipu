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
    /// Export after the caller has proved exact catalog membership. An absent
    /// registry entry is empty only after a successful fact read; staging
    /// graphs and orphaned facts must never be classified as empty.
    pub(super) fn export_declared_set_member(&self, graph: &str) -> Result<Vec<super::GraphFact>> {
        let Some(g) = self.lookup(graph)? else {
            self.conn
                .query_row("SELECT count(*) FROM facts WHERE 0", [], |r| {
                    r.get::<_, i64>(0)
                })?;
            return Ok(Vec::new());
        };
        match self.graph_class(g)?.as_deref() {
            Some("committed") => self.export_routed_graph(graph),
            Some(_) => Err(refused("declared member is not committed")),
            None => {
                let facts = self.graph_facts(g)?;
                if facts.is_empty() {
                    Ok(facts)
                } else {
                    Err(refused("unregistered member has facts"))
                }
            }
        }
    }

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
