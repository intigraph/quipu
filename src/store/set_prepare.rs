//! Offline graph-set preparation. Legacy remains authoritative throughout.
//!
//! The destination is a fresh, empty, explicitly adopted file whose identity
//! already occurs in an unpublished planning catalog. A sealed intent commits
//! before import; the whole set and its completion marker then commit together.
//! Enrollment, delta catchup, catalog publication and retirement are separate
//! barriers. This module cannot claim to have crossed any of them.
use super::{GraphFact, Store, graph_multiset_sha256};
use crate::{Error, Result, graph_catalog::GraphSetCatalog};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;

#[path = "set_prepare_chunks.rs"]
mod chunks;
#[path = "set_prepare_io.rs"]
mod io;
#[path = "set_prepare_size.rs"]
mod size;
#[path = "set_prepare_stream.rs"]
mod stream;
#[cfg(test)]
#[path = "set_prepare_tests.rs"]
mod tests;

const TABLE: &str = "graph_set_prepare";
const MAX_BYTES: usize = 256 * 1024 * 1024;

fn refused(message: impl std::fmt::Display) -> Error {
    Error::PolicyDenied(format!("graph-set preparation: {message}"))
}

/// Physical file and log identity, independent of catalog route generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilePin {
    pub store_id: String,
    pub log_epoch: String,
    pub device: u64,
    pub inode: u64,
}

impl FilePin {
    pub(super) fn read(store: &Store) -> Result<Self> {
        let path = store
            .conn
            .path()
            .ok_or_else(|| refused("disk file required"))?;
        let meta = std::fs::symlink_metadata(path).map_err(refused)?;
        if !meta.is_file() {
            return Err(refused("regular disk file required"));
        }
        Ok(Self {
            store_id: store.store_id()?,
            log_epoch: store.log_epoch()?,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
}

/// Preparation stops before writable admission, never at a migration-done state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Intent,
    AwaitingAdmission,
    Abandoned,
}

/// Current-state equality evidence for one exact member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    #[serde(default, skip_serializing_if = "MemberState::is_copied")]
    pub state: MemberState,
    pub graph: String,
    pub count: usize,
    pub multiset_sha256: String,
}

/// State at the sealed source transaction; later catch-up may add facts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemberState {
    #[default]
    Copied,
    Empty,
}

impl MemberState {
    fn is_copied(&self) -> bool {
        *self == Self::Copied
    }
}

/// Durable set-level evidence; route generation is deliberately separate
/// from the actual source and destination ownership epochs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub version: u32,
    pub phase: Phase,
    pub source: FilePin,
    pub destination: FilePin,
    pub source_transaction: i64,
    pub prepared_at: String,
    pub catalog_sha256: String,
    pub catalog_revision: u64,
    pub route_generation: u64,
    pub members: Vec<Member>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    source: Option<String>,
    subject: String,
    predicate: String,
    // IRI or lossless typed bytes. File-local reference IDs never cross files.
    object: std::result::Result<String, Vec<u8>>,
    valid_from: String,
}

impl Fact {
    fn seal(f: GraphFact) -> Self {
        Self {
            source: f.source,
            subject: f.fact.subject,
            predicate: f.fact.predicate,
            object: f.fact.object.map_err(|v| v.to_bytes()),
            valid_from: f.fact.valid_from,
        }
    }
    fn unseal(&self) -> Result<GraphFact> {
        let object = match &self.object {
            Ok(iri) => Ok(iri.clone()),
            Err(bytes) => {
                let value = crate::Value::from_bytes(bytes)?;
                if matches!(value, crate::Value::Ref(_)) {
                    return Err(refused("sealed literal contains a file-local reference"));
                }
                Err(value)
            }
        };
        Ok(GraphFact {
            source: self.source.clone(),
            fact: super::SliceFact {
                subject: self.subject.clone(),
                predicate: self.predicate.clone(),
                object,
                valid_from: self.valid_from.clone(),
            },
        })
    }
}

/// Opaque sealed plan. Construct through `plan_graph_set_prepare`; callers
/// cannot replace membership, payload or ownership pins independently.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    status: Status,
    catalog: Vec<u8>,
    facts: Vec<Vec<Fact>>,
    /// Never sealed: an older release refuses an unknown journal field. The
    /// intent transaction leaves the index itself in the owner instead.
    #[serde(skip)]
    substring_index: bool,
}

impl Plan {
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Whether the source had a complete substring index at the captured cut.
    /// The owner then gets one too, because enrollment freezes its schema.
    pub fn source_has_substring_index(&self) -> bool {
        self.substring_index
    }

    fn verify(&self) -> Result<()> {
        verify_set(&self.status, &self.catalog)?;
        if self.status.members.len() != self.facts.len() {
            return Err(refused("invalid sealed set membership"));
        }
        for (member, rows) in self.status.members.iter().zip(&self.facts) {
            let facts = rows.iter().map(Fact::unseal).collect::<Result<Vec<_>>>()?;
            let digest = graph_multiset_sha256(&member.graph, &facts);
            verify_member(member, rows.len(), &digest)?;
        }
        Ok(())
    }
}

/// Everything about a sealed plan that does not depend on its facts.
fn verify_set(status: &Status, catalog: &[u8]) -> Result<()> {
    if status.catalog_sha256 != hex::encode(Sha256::digest(catalog)) {
        return Err(refused("sealed catalog digest mismatch"));
    }
    let catalog = GraphSetCatalog::from_json(catalog)?;
    let owner = catalog
        .physical()
        .routes()
        .find(|r| {
            r.store_id == status.destination.store_id && r.log_epoch == status.destination.log_epoch
        })
        .ok_or_else(|| refused("sealed catalog does not pin destination"))?;
    let legacy = catalog
        .physical()
        .legacy_participant()
        .ok_or_else(|| refused("sealed catalog lacks legacy pin"))?;
    let members: Vec<_> = status.members.iter().map(|m| m.graph.as_str()).collect();
    if catalog.owner_graphs(&owner.graph)? != members
        || catalog.physical().revision() != status.catalog_revision
        || owner.generation != status.route_generation
        || legacy.store_id != status.source.store_id
        || legacy.log_epoch != status.source.log_epoch
    {
        return Err(refused("journal does not contain the complete pinned set"));
    }
    if status.version != 1 || members.is_empty() {
        return Err(refused("invalid sealed set membership"));
    }
    if members.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(refused("sealed membership is not exact and sorted"));
    }
    Ok(())
}

/// The stored facts of one member are the ones its status names.
fn verify_member(member: &Member, count: usize, multiset_sha256: &str) -> Result<()> {
    if (member.state == MemberState::Empty && member.count != 0)
        || count != member.count
        || multiset_sha256 != member.multiset_sha256
    {
        return Err(refused("sealed member digest mismatch"));
    }
    Ok(())
}

impl Store {
    /// Capture all members from ONE source snapshot, without writing either
    /// file. The planning catalog must pin both actual files and their epochs.
    /// No explicit subset can be supplied: selecting any member selects its set.
    pub fn plan_graph_set_prepare(
        &self,
        source: &Store,
        catalog_bytes: &[u8],
        graph: &str,
    ) -> Result<Plan> {
        let catalog = GraphSetCatalog::from_json(catalog_bytes)?;
        if catalog.member_is_routed(graph) != Some(true) {
            return Err(refused("select a routed graph-set member"));
        }
        let owner_key = catalog.owner_key(graph).unwrap();
        let owner = catalog
            .physical()
            .routes()
            .find(|r| r.graph == owner_key)
            .unwrap();
        self.prepare_empty()?;
        source.conn.execute_batch("SAVEPOINT quipu_set_capture")?;
        let captured = (|| {
            let source_pin = FilePin::read(source)?;
            let destination = FilePin::read(self)?;
            let legacy = catalog
                .physical()
                .legacy_participant()
                .ok_or_else(|| refused("explicit legacy pin required"))?;
            if legacy.store_id != source_pin.store_id
                || legacy.log_epoch != source_pin.log_epoch
                || owner.store_id != destination.store_id
                || owner.log_epoch != destination.log_epoch
                || source_pin.store_id == destination.store_id
                || (source_pin.device, source_pin.inode) == (destination.device, destination.inode)
            {
                return Err(refused(
                    "planning catalog does not match distinct live file identities/epochs",
                ));
            }
            let graphs = catalog.owner_graphs(graph)?;
            // Conservative JSON headroom covers catalog byte-array expansion,
            // escaped pins/member names, counts, seals and fixed status fields.
            // Refuse before export even when facts fit but the complete plan cannot.
            let pin_bytes = [
                &source_pin.store_id,
                &source_pin.log_epoch,
                &destination.store_id,
                &destination.log_epoch,
            ]
            .iter()
            .map(|s| s.len() as u64)
            .sum::<u64>();
            let reserve = 4096u64
                .saturating_add((catalog_bytes.len() as u64).saturating_mul(4))
                .saturating_add(pin_bytes.saturating_mul(6))
                .saturating_add(
                    graphs
                        .iter()
                        .map(|g| 256u64.saturating_add((g.len() as u64).saturating_mul(6)))
                        .sum::<u64>(),
                );
            source
                .prepare_source_size_floor(&graphs, chunks::TOTAL_BYTES.saturating_sub(reserve))?;
            let mut members = Vec::new();
            let mut payload = Vec::new();
            for graph in graphs {
                let facts = source.export_declared_set_member(graph)?;
                members.push(Member {
                    state: if facts.is_empty() {
                        MemberState::Empty
                    } else {
                        MemberState::Copied
                    },
                    graph: graph.into(),
                    count: facts.len(),
                    multiset_sha256: graph_multiset_sha256(graph, &facts),
                });
                payload.push(facts.into_iter().map(Fact::seal).collect());
            }
            let plan = Plan {
                catalog: catalog_bytes.to_vec(),
                status: Status {
                    version: 1,
                    phase: Phase::Intent,
                    source: source_pin,
                    destination,
                    source_transaction: source.latest_tx_id()?,
                    prepared_at: crate::time::now_iso(),
                    catalog_sha256: hex::encode(Sha256::digest(catalog_bytes)),
                    catalog_revision: catalog.physical().revision(),
                    route_generation: owner.generation,
                    members,
                },
                facts: payload,
                substring_index: source.substring_index_ready()?,
            };
            plan.journal_size(chunks::TOTAL_BYTES)?;
            plan.verify()?;
            Ok(plan)
        })();
        source.conn.execute_batch("RELEASE quipu_set_capture")?;
        captured
    }

    fn prepare_empty(&self) -> Result<()> {
        super::ownership_startup::require_unenrolled(&self.conn)?;
        let any: bool = self
            .conn
            .query_row("SELECT EXISTS(SELECT 1 FROM facts)", [], |r| r.get(0))?;
        if any || self.read_prepare()?.is_some() {
            return Err(refused(
                "destination must be fresh and empty; use set-recover for an existing intent",
            ));
        }
        Ok(())
    }
}
