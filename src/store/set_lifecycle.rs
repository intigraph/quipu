//! Shared append-only offline lifecycle journal, outside transferable stores.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

impl super::Store {
    /// Shared forward-fence/reverse digest of sorted canonical N-Quads.
    /// Comments seal claim attribution, exact native literals and valid times.
    pub fn member_current_digest(&self, graph: &str) -> Result<String> {
        self.member_current_digest_of(graph, &self.export_routed_graph(graph)?)
    }

    pub(super) fn member_current_digest_of(
        &self,
        graph: &str,
        facts: &[super::GraphFact],
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        let iri = |s: &str| -> Result<String> {
            if let Some(blank) = s.strip_prefix("_:") {
                Ok(oxrdf::BlankNode::new(blank).map_err(refused)?.to_string())
            } else {
                Ok(oxrdf::NamedNode::new(s).map_err(refused)?.to_string())
            }
        };
        let graph_term = oxrdf::NamedNode::new(graph).map_err(refused)?;
        let mut lines = Vec::new();
        for f in facts {
            let (object, native) = match &f.fact.object {
                Ok(id) => (iri(id)?, None),
                Err(value) => (
                    crate::rdf::value_to_term(self, value)?.to_string(),
                    Some(hex::encode(value.to_bytes())),
                ),
            };
            let metadata =
                serde_json::to_string(&(&f.fact.valid_from, &f.source, native)).map_err(refused)?;
            lines.push(format!(
                "{} {} {} {} . # {}\n",
                iri(&f.fact.subject)?,
                oxrdf::NamedNode::new(&f.fact.predicate).map_err(refused)?,
                object,
                graph_term,
                metadata
            ));
        }
        lines.sort();
        let mut digest = Sha256::new();
        for line in lines {
            digest.update(line.as_bytes());
        }
        Ok(hex::encode(digest.finalize()))
    }
}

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

#[derive(Clone, Debug, Serialize, Deserialize)]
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

pub(crate) fn refused(why: impl std::fmt::Display) -> Error {
    Error::PolicyDenied(format!("graph-set lifecycle: {why}"))
}

pub(crate) struct Journal {
    file: File,
    pub records: Vec<Record>,
}

impl Journal {
    /// Reverse never creates a missing journal or reconstructs forward proof.
    pub fn open(path: &Path, execute: bool) -> Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(execute)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(refused)?;
        let meta = file.metadata().map_err(refused)?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o077 != 0
            || meta.len() > 16 * 1024 * 1024
        {
            return Err(refused("journal must be a protected bounded regular file"));
        }
        rustix::fs::flock(
            &file,
            if execute {
                rustix::fs::FlockOperation::NonBlockingLockExclusive
            } else {
                rustix::fs::FlockOperation::NonBlockingLockShared
            },
        )
        .map_err(refused)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(refused)?;
        if bytes.len() > 16 * 1024 * 1024 || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
            return Err(refused(
                "journal is oversized or has an incomplete trailing record",
            ));
        }
        let records = bytes
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|line| serde_json::from_slice(line).map_err(refused))
            .collect::<Result<_>>()?;
        Ok(Self { file, records })
    }

    pub fn append(&mut self, record: Record) -> Result<()> {
        use std::io::{Seek, SeekFrom};
        let mut bytes = serde_json::to_vec(&record).map_err(refused)?;
        bytes.push(b'\n');
        self.file.seek(SeekFrom::End(0)).map_err(refused)?;
        self.file.write_all(&bytes).map_err(refused)?;
        self.file.sync_all().map_err(refused)?;
        self.records.push(record);
        Ok(())
    }
}
