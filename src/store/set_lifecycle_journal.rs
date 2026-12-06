//! Protected append-only coordinator evidence beside the catalog.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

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
    pub fn open(path: &Path, catalog: &Path, execute: bool) -> Result<Self> {
        if path == catalog
            || path
                .parent()
                .ok_or_else(|| refused("journal needs a parent"))?
                .canonicalize()
                .map_err(refused)?
                != catalog
                    .parent()
                    .ok_or_else(|| refused("catalog needs a parent"))?
                    .canonicalize()
                    .map_err(refused)?
        {
            return Err(refused("coordinator journal must be beside the catalog"));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .append(execute)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(refused)?;
        let meta = file.metadata().map_err(refused)?;
        use std::os::unix::fs::PermissionsExt;
        if !meta.is_file()
            || meta.permissions().mode() & 0o022 != 0
            || meta.len() > 16 * 1024 * 1024
        {
            return Err(refused("invalid coordinator journal file"));
        }
        rustix::fs::flock(
            &file,
            if execute {
                rustix::fs::FlockOperation::NonBlockingLockExclusive
            } else {
                rustix::fs::FlockOperation::NonBlockingLockShared
            },
        )
        .map_err(|_| refused("coordinator journal is in use"))?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(refused)?;
        if bytes.len() > 16 * 1024 * 1024 || !bytes.ends_with(b"\n") {
            return Err(refused("incomplete or oversized coordinator journal"));
        }
        let records = bytes
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).map_err(refused))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { file, records })
    }

    pub fn append(&mut self, record: Record) -> Result<()> {
        let mut bytes = serde_json::to_vec(&record).map_err(refused)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes).map_err(refused)?;
        self.file.sync_all().map_err(refused)?;
        self.records.push(record);
        Ok(())
    }
}
