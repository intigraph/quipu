//! Offline retained-state reverse of one complete prepared graph set.
use super::set_lifecycle::{
    journal::{Binding, Journal, Record, Step},
    refused,
};
use super::set_prepare::{FilePin, Phase};
use super::{GraphFact, OwnerLock, ReversePlan, ReverseState, Store};
use crate::{Result, graph_catalog::GraphSetCatalog};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

/// Immutable inputs for retry: keep both catalog documents beside the journal.
pub struct Request<'a> {
    pub graph_set: &'a [u8],
    pub next_catalog: &'a [u8],
    pub graph: &'a str,
    pub journal: &'a Path,
    /// Live catalog to replace only after every member is proven and lifted.
    pub catalog: &'a Path,
    pub execute: bool,
}

#[derive(Debug, Serialize)]
pub struct MemberStatus {
    pub graph: String,
    pub state: &'static str,
    pub owner_facts: usize,
    pub multiset_sha256: String,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub members: Vec<MemberStatus>,
    pub catalog_published: bool,
    pub catalog_revision: u64,
}

struct Member {
    graph: String,
    sealed: String,
    facts: Vec<GraphFact>,
    last: Record,
}

/// Native offline operator adapter: S1 authenticates the stopped owner before
/// its admitted writer becomes the exclusive read-only reconciliation source.
#[cfg(feature = "ownership-witness-s3")]
pub fn reverse_pilot_set(
    config: &crate::config::IngestPilotConfig,
    legacy_config: Option<&crate::config::IngestPilotConfig>,
    legacy_path: &Path,
    owner_path: &Path,
    request: &Request<'_>,
) -> Result<Status> {
    use super::ownership_admission::{EnrolledStartup, admit};
    use super::set_cutover::routed_witness;
    let legacy_db = legacy_path
        .to_str()
        .ok_or_else(|| refused("non-UTF8 legacy path"))?;
    let owner_db = owner_path
        .to_str()
        .ok_or_else(|| refused("non-UTF8 owner path"))?;
    // Reject stale evidence before S1 can replace either startup receipt.
    // Drop both preview connections before acquiring the exclusive WAL lock.
    {
        let owner = Store::open_read_only(owner_db)?;
        let mut legacy = Store::open_read_only(legacy_db)?;
        legacy.reverse_from(
            &owner,
            &Request {
                execute: false,
                ..*request
            },
            "",
        )?;
    }
    let current = GraphSetCatalog::from_json(request.graph_set)?;
    let route = current
        .logical_route(request.graph)
        .ok_or_else(|| refused("missing owner route"))?;
    let source = routed_witness(config, &route)?;
    let admission = admit(
        owner_path,
        &EnrolledStartup {
            inventory: &config.inventory,
            witness: &source,
        },
    )?;
    let mut owner = super::lock_owner_file(owner_db)?;
    owner.pin_admission(admission)?;
    let mut legacy = if let Some(config) = legacy_config {
        let route = current
            .physical()
            .legacy_participant()
            .ok_or_else(|| refused("missing legacy participant"))?;
        let source = routed_witness(config, route)?;
        Store::open_enrolled(
            legacy_db,
            &EnrolledStartup {
                inventory: &config.inventory,
                witness: &source,
            },
        )?
    } else if request.execute {
        Store::open(legacy_db)?
    } else {
        Store::open_read_only(legacy_db)?
    };
    legacy.reverse_graph_set(&owner, request, &crate::time::now_iso())
}

fn validate_catalogs(current: &GraphSetCatalog, next: &GraphSetCatalog, graph: &str) -> Result<()> {
    let c = current.physical();
    let n = next.physical();
    let key = current
        .owner_key(graph)
        .ok_or_else(|| refused("unknown set member"))?;
    if current.member_is_routed(graph) != Some(true)
        || c.revision().checked_add(1) != Some(n.revision())
        || c.legacy_store_id() != n.legacy_store_id()
        || c.legacy_participant() != n.legacy_participant()
        || !c.routes().filter(|r| r.graph != key).eq(n.routes())
    {
        return Err(refused(
            "successor must remove exactly this owner at revision R+1",
        ));
    }
    for route in n.routes() {
        if current.owner_graphs(&route.graph)? != next.owner_graphs(&route.graph)? {
            return Err(refused("unrelated membership changed"));
        }
    }
    let root = crate::schema::ROOT_GRAPH_IRI;
    let mut expected: BTreeSet<_> = current.owner_graphs(root)?.into_iter().collect();
    expected.extend(current.owner_graphs(graph)?);
    if expected != next.owner_graphs(root)?.into_iter().collect() {
        return Err(refused(
            "successor legacy membership must add the complete set",
        ));
    }
    Ok(())
}

impl Store {
    /// Caller supplies the stopped owner's exclusive lock and a legitimately
    /// opened legacy writer. Existing admission/commit fences remain in force.
    /// A changed retained member refuses before ANY member is advanced.
    pub fn reverse_graph_set(
        &mut self,
        owner: &OwnerLock,
        req: &Request<'_>,
        at: &str,
    ) -> Result<Status> {
        if req.execute {
            self.ensure_ownership_writable()?;
            self.writer_lease
                .as_ref()
                .ok_or_else(|| refused("disk writer lease required"))?
                .claim_exclusive()?;
        }
        // Revalidate the complete packet with both files held before any step.
        self.reverse_from(owner.reader(), req, at)
    }

    fn reverse_from(&mut self, owner: &Store, req: &Request<'_>, at: &str) -> Result<Status> {
        if !self.conn.is_autocommit() {
            return Err(refused("reverse requires durable transaction boundaries"));
        }
        let current = GraphSetCatalog::from_json(req.graph_set)?;
        let next = GraphSetCatalog::from_json(req.next_catalog)?;
        validate_catalogs(&current, &next, req.graph)?;
        let prepared = owner
            .read_prepare()?
            .map(|plan| plan.status().clone())
            .ok_or_else(|| refused("missing preparation journal"))?;
        if prepared.phase != Phase::AwaitingAdmission
            || prepared.catalog_sha256 != hex::encode(Sha256::digest(req.graph_set))
            || FilePin::read(self)? != prepared.source
            || current.owner_graphs(req.graph)?
                != prepared
                    .members
                    .iter()
                    .map(|m| m.graph.as_str())
                    .collect::<Vec<_>>()
        {
            return Err(refused("preparation, catalog or legacy identity changed"));
        }
        let route = current
            .logical_route(req.graph)
            .ok_or_else(|| refused("missing owner route"))?;
        if route.store_id != prepared.destination.store_id
            || route.log_epoch != prepared.destination.log_epoch
        {
            return Err(refused("owner epoch changed"));
        }
        let parent = req
            .catalog
            .parent()
            .ok_or_else(|| refused("catalog needs a parent directory"))?;
        if req
            .journal
            .parent()
            .map(Path::canonicalize)
            .transpose()
            .map_err(refused)?
            != Some(parent.canonicalize().map_err(refused)?)
        {
            return Err(refused("lifecycle journal must be beside the live catalog"));
        }
        let live = catalog_bytes(req.catalog)?;
        if live != req.graph_set && live != req.next_catalog {
            return Err(refused("live catalog differs from both pinned documents"));
        }
        let binding = Binding {
            version: 1,
            set_id: route.store_id.clone(),
            catalog_sha256: hex::encode(Sha256::digest(req.graph_set)),
            preparation_sha256: hex::encode(Sha256::digest(
                serde_json::to_vec(&prepared).map_err(refused)?,
            )),
        };
        let mut journal = Journal::existing(req.journal, &binding, req.execute)?;
        if journal.records.iter().any(|r| {
            !prepared
                .members
                .iter()
                .any(|m| m.graph == r.member_graph_iri)
        }) {
            return Err(refused("coordinator contains an unprepared member"));
        }
        let mut members = Vec::new();
        for prepared_member in &prepared.members {
            let graph = &prepared_member.graph;
            let records: Vec<_> = journal
                .records
                .iter()
                .filter(|r| r.set_id == route.store_id && r.member_graph_iri == *graph)
                .collect();
            let seal = records
                .iter()
                .find(|r| r.step == Step::Fenced)
                .ok_or_else(|| refused(format!("missing forward fence seal for {graph}")))?;
            let last = records
                .last()
                .ok_or_else(|| refused("missing member record"))?;
            let steps = [
                Step::Admitted,
                Step::Fenced,
                Step::Forwarded,
                Step::Published,
                Step::Reconciling,
                Step::Reversed,
            ];
            if records.len() < 4
                || !records
                    .iter()
                    .map(|r| r.step)
                    .eq(steps.into_iter().take(records.len()))
                || records.iter().any(|r| {
                    r.owner_file_epoch != route.log_epoch
                        || (r.step != Step::Admitted
                            && r.legacy_current_digest != seal.legacy_current_digest)
                })
            {
                return Err(refused(
                    "member journal has a changed seal, epoch or unfinished forward crossing",
                ));
            }
            let sealed = seal
                .legacy_current_digest
                .as_deref()
                .ok_or_else(|| refused("missing forward fence digest"))?;
            let facts = owner.export_routed_graph(graph)?;
            let plan = ReversePlan {
                graph,
                catalog_revision: current.physical().revision(),
                generation: route.generation,
            };
            let state = self.retained_reverse_state(&plan, &facts, sealed)?;
            if matches!(state, ReverseState::Proven | ReverseState::Lifted)
                && self.member_current_digest(graph)?
                    != self.member_current_digest_of(graph, &facts)?
            {
                return Err(refused("previously proven member no longer equals owner"));
            }
            if live == req.next_catalog && state != ReverseState::Lifted {
                return Err(refused(
                    "catalog was published before reconciliation completed",
                ));
            }
            members.push(Member {
                graph: graph.clone(),
                sealed: sealed.into(),
                facts,
                last: (*last).clone(),
            });
        }
        let mut statuses = Vec::new();
        for member in members {
            let plan = ReversePlan {
                graph: &member.graph,
                catalog_revision: current.physical().revision(),
                generation: route.generation,
            };
            let mut state = self.retained_reverse_state(&plan, &member.facts, &member.sealed)?;
            if req.execute {
                if member.last.step == Step::Published {
                    journal.append(Record {
                        step: Step::Reconciling,
                        ts: at.into(),
                        tx_id: self.latest_tx_id()?,
                        ..member.last.clone()
                    })?;
                }
                while state != ReverseState::Lifted {
                    // Each step owns exactly one outer transaction. Hold the
                    // enrolled lineage permit through its physical completion.
                    state = self.ownership_operation(|legacy| {
                        legacy.retained_reverse_step(&plan, &member.facts, &member.sealed, at)
                    })?;
                }
                if self.member_current_digest(&member.graph)?
                    != self.member_current_digest_of(&member.graph, &member.facts)?
                {
                    return Err(refused(
                        "reconciled member differs from exact owner current state",
                    ));
                }
                if member.last.step != Step::Reversed {
                    journal.append(Record {
                        step: Step::Reversed,
                        ts: at.into(),
                        tx_id: self.latest_tx_id()?,
                        ..member.last
                    })?;
                }
            }
            statuses.push(MemberStatus {
                graph: member.graph.clone(),
                state: state.as_str(),
                owner_facts: member.facts.len(),
                multiset_sha256: self.member_current_digest_of(&member.graph, &member.facts)?,
            });
        }
        let mut published = live == req.next_catalog;
        if req.execute && !published {
            publish_catalog(req.catalog, req.graph_set, req.next_catalog)?;
            published = true;
        }
        Ok(Status {
            members: statuses,
            catalog_published: published,
            catalog_revision: next.physical().revision(),
        })
    }
}

pub(super) fn catalog_bytes(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(refused)?;
    let meta = file.metadata().map_err(refused)?;
    if !meta.is_file() || meta.permissions().mode() & 0o022 != 0 || meta.len() > 1024 * 1024 {
        return Err(refused("catalog must be a protected bounded regular file"));
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(refused)?;
    if bytes.len() > 1024 * 1024 {
        return Err(refused("catalog exceeds byte bound"));
    }
    Ok(bytes)
}

fn publish_catalog(path: &Path, expected: &[u8], next: &[u8]) -> Result<()> {
    use std::io::Write;
    if catalog_bytes(path)? != expected {
        return Err(refused("catalog changed before publication"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| refused("missing catalog parent"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(refused)?;
    file.write_all(next).map_err(refused)?;
    file.as_file().sync_all().map_err(refused)?;
    file.persist(path).map_err(refused)?;
    std::fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(refused)?;
    Ok(())
}

#[cfg(test)]
#[path = "set_reverse_tests.rs"]
mod tests;
