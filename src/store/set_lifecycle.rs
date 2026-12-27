//! Shared offline lifecycle evidence and current-state seals.
use crate::{Error, Result};

#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
#[path = "set_lifecycle_admission.rs"]
pub(in crate::store) mod admission;
#[path = "set_lifecycle_compare.rs"]
pub(in crate::store) mod compare;
#[path = "set_lifecycle_digest.rs"]
pub(crate) mod digest;
#[path = "set_lifecycle_journal.rs"]
pub(crate) mod journal;
#[path = "set_lifecycle_proof.rs"]
pub(in crate::store) mod proof;
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub use admission::{AdmissionRefusal, Admit, admit};

pub(crate) fn refused(why: impl std::fmt::Display) -> Error {
    Error::PolicyDenied(format!("graph-set lifecycle: {why}"))
}

/// A member scan follows an index, so on a busy disk it waits for one page at
/// a time. A mapped file lets the kernel read the surroundings of each miss.
/// `SQLite` maps at most the first two gigabytes; the rest is read as before.
#[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub(in crate::store) fn read_ahead(store: &super::Store) -> Result<()> {
    store.conn.pragma_update(None, "mmap_size", i64::MAX)?;
    store.conn.pragma_update(None, "cache_size", -262_144)?;
    Ok(())
}

/// Whether the prepared owner holds the compact vector mirror. The stop calls
/// this before it reads a credential, takes a lease or writes a fence: once the
/// file is enrolled the mirror cannot be added, and the server that starts after
/// the stop would search without it. `required` turns a missing mirror into a
/// refusal that names the way out.
pub fn check_compact_vectors(owner: &std::path::Path, required: bool) -> Result<bool> {
    let path = owner
        .to_str()
        .ok_or_else(|| refused("UTF-8 path required"))?;
    let store = super::Store::open_read_only(path)?;
    let installed = store.compact_vectors_installed()?;
    if installed || !required {
        return Ok(installed);
    }
    let remedy = if store.is_enrolled()? {
        "The file is enrolled, so the mirror cannot be added any more: prepare and enroll \
         a new owner file with this release. Or repeat this command without \
         --compact-vectors; the server then starts without the mirror and warns"
    } else {
        "Before enrollment, repeat `quipu pilot set-recover --owner-file OWNER --graph-set \
         PLAN --execute` with this release, which installs the mirror"
    };
    Err(refused(format!(
        "the owner file has no compact vector mirror, which [quipu.search] compact_vectors = \
         true needs; this command changed nothing. {remedy}"
    )))
}

impl super::Store {
    /// Export after the caller has proved exact catalog membership.
    pub(super) fn export_declared_set_member(&self, graph: &str) -> Result<Vec<super::GraphFact>> {
        match self.declared_set_member(graph)? {
            Some(g) => self.graph_facts(g),
            None => Ok(Vec::new()),
        }
    }

    /// The graph of an exact set member, or `None` for an empty one. An absent
    /// registry entry is empty only after a successful fact read; staging
    /// graphs and orphaned facts must never be classified as empty.
    fn declared_set_member(&self, graph: &str) -> Result<Option<i64>> {
        let Some(g) = self.lookup(graph)? else {
            self.conn
                .query_row("SELECT count(*) FROM facts WHERE 0", [], |r| {
                    r.get::<_, i64>(0)
                })?;
            return Ok(None);
        };
        match self.graph_class(g)?.as_deref() {
            Some("committed") => Ok(Some(g)),
            Some(_) => Err(refused("declared member is not committed")),
            None if self.graph_facts(g)?.is_empty() => Ok(None),
            None => Err(refused("unregistered member has facts")),
        }
    }

    /// Versioned current-state seal shared by admission and reverse.
    pub fn member_current_digest(&self, graph: &str) -> Result<String> {
        digest::current_state_digest(self, graph)
    }

    /// The same seal over facts that a test holds in memory.
    #[cfg(test)]
    pub(super) fn member_current_digest_of(
        &self,
        graph: &str,
        facts: &[super::GraphFact],
    ) -> Result<String> {
        digest::digest_facts(self, graph, facts)
    }
}
