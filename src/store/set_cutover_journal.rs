//! Shared offline lifecycle records. Logical appends use atomic file replacement.
use super::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Step {
    Admitted,
    Fenced,
    Forwarded,
    Published,
    Reconciling,
    Reversed,
    Retired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub set_id: String,
    pub member_graph_iri: String,
    pub step: Step,
    pub legacy_current_digest: String,
    pub owner_file_epoch: String,
    pub tx_id: i64,
    pub ts: String,
}

pub(crate) struct Journal {
    pub records: Vec<Record>,
}

impl Journal {
    pub fn read(path: &Path) -> Result<Self> {
        let file = super::super::ownership_latch::no_follow(OpenOptions::new().read(true))
            .open(path)
            .map_err(refused)?;
        super::super::ownership_latch::regular(&file)?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(refused)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(refused("coordinator journal exceeds byte bound"));
        }
        let journal = Self {
            records: serde_json::from_slice(&bytes).map_err(refused)?,
        };
        let mut checked = Self {
            records: Vec::new(),
        };
        for record in &journal.records {
            checked.push(record.clone())?;
        }
        Ok(journal)
    }

    pub fn last(&self, set: &str, graph: &str) -> Option<&Record> {
        self.records
            .iter()
            .rev()
            .find(|r| r.set_id == set && r.member_graph_iri == graph)
    }

    pub fn push(&mut self, record: Record) -> Result<()> {
        let previous = self.last(&record.set_id, &record.member_graph_iri);
        let legal = match previous {
            None => record.step == Step::Admitted,
            Some(old) => {
                old.owner_file_epoch == record.owner_file_epoch
                    && matches!(
                        (old.step, record.step),
                        (Step::Admitted, Step::Fenced)
                            | (Step::Fenced, Step::Forwarded)
                            | (Step::Forwarded, Step::Published)
                            | (Step::Published, Step::Reconciling)
                            | (Step::Reconciling, Step::Reversed)
                            | (Step::Reversed, Step::Retired)
                    )
                    && (old.step == Step::Admitted
                        || old.legacy_current_digest == record.legacy_current_digest)
            }
        };
        if !legal
            || record.set_id.is_empty()
            || record.owner_file_epoch.is_empty()
            || record.tx_id < 0
            || record.ts.is_empty()
            || record.member_graph_iri == crate::schema::ROOT_GRAPH_IRI
            || oxrdf::NamedNode::new(&record.member_graph_iri).is_err()
            || (record.step != Step::Admitted
                && (record.legacy_current_digest.len() != 64
                    || !record
                        .legacy_current_digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())))
        {
            return Err(refused("invalid coordinator transition or member record"));
        }
        self.records.push(record);
        Ok(())
    }

    /// Caller holds the coordinator latch for the whole operation. Existing
    /// history is retained; a crash exposes the old or complete new list.
    pub(in crate::store) fn persist(
        &self,
        token: &super::super::ownership_latch::Transition,
    ) -> Result<()> {
        let path = token.path();
        let bytes = serde_json::to_vec(&self.records).map_err(refused)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(refused("coordinator journal exceeds byte bound"));
        }
        let staged = super::super::ownership_latch::sibling(path, ".staged")?;
        let mut file = super::super::ownership_latch::no_follow(
            OpenOptions::new().write(true).create(true).truncate(false),
        )
        .open(&staged)
        .map_err(refused)?;
        super::super::ownership_latch::regular(&file)?;
        file.set_len(0).map_err(refused)?;
        file.write_all(&bytes).map_err(refused)?;
        file.sync_all().map_err(refused)?;
        std::fs::rename(staged, path).map_err(refused)?;
        File::open(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
        .and_then(|dir| dir.sync_all())
        .map_err(refused)
    }
}
