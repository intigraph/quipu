//! Protected append-only coordinator journal, held exclusively through a run.
use super::{Refusal, refused};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const MAX: u64 = 16 * 1024 * 1024;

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
    pub legacy_current_digest: Option<String>,
    pub owner_file_epoch: String,
    pub tx_id: i64,
    pub ts: String,
}

pub(crate) struct Journal {
    file: Option<File>,
    pub records: Vec<Record>,
    size: u64,
}

impl Journal {
    pub fn open(path: &Path, execute: bool) -> Result<Self> {
        let err = |e| refused(Refusal::Journal, e);
        let file = OpenOptions::new()
            .read(true)
            .append(execute)
            .create(execute)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path);
        let mut file = match file {
            Ok(f) => f,
            Err(e) if !execute && e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    file: None,
                    records: vec![],
                    size: 0,
                });
            }
            Err(e) => return Err(err(e)),
        };
        let meta = file.metadata().map_err(err)?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o077 != 0
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.nlink() != 1
            || meta.len() > MAX
        {
            return Err(refused(
                Refusal::Journal,
                "journal must be bounded, owner-only, regular and unaliased",
            ));
        }
        rustix::fs::flock(
            &file,
            if execute {
                rustix::fs::FlockOperation::NonBlockingLockExclusive
            } else {
                rustix::fs::FlockOperation::NonBlockingLockShared
            },
        )
        .map_err(|e| refused(Refusal::Busy, e))?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if bytes.len() as u64 > MAX || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
            return Err(refused(
                Refusal::Journal,
                "oversized or incomplete journal; no automatic truncation",
            ));
        }
        let records = bytes
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|line| serde_json::from_slice(line).map_err(|e| refused(Refusal::Journal, e)))
            .collect::<Result<Vec<Record>>>()?;
        // A crash after any complete record is recoverable. A malformed phase
        // sequence is never treated as fresh admission.
        let mut last = std::collections::BTreeMap::new();
        for record in &records {
            let prior = last.insert((&record.set_id, &record.member_graph_iri), record.step);
            if (prior.is_none() && record.step != Step::Admitted)
                || (record.step == Step::Fenced && prior != Some(Step::Admitted))
                || (record.step == Step::Admitted && prior.is_some())
                || (record.step == Step::Fenced
                    && record
                        .legacy_current_digest
                        .as_ref()
                        .is_none_or(|d| d.len() != 64 || !d.bytes().all(|b| b.is_ascii_hexdigit())))
            {
                return Err(refused(
                    Refusal::Journal,
                    "invalid member record sequence or digest",
                ));
            }
        }
        if execute {
            file.sync_all().map_err(err)?;
            File::open(path.parent().unwrap_or(Path::new(".")))
                .and_then(|f| f.sync_all())
                .map_err(err)?;
        }
        Ok(Self {
            file: Some(file),
            size: bytes.len() as u64,
            records,
        })
    }

    pub fn append(&mut self, record: &Record) -> Result<()> {
        let mut bytes = serde_json::to_vec(record).map_err(|e| refused(Refusal::Journal, e))?;
        bytes.push(b'\n');
        if self.size + bytes.len() as u64 > MAX {
            return Err(refused(Refusal::Journal, "journal byte bound exceeded"));
        }
        let f = self
            .file
            .as_mut()
            .ok_or_else(|| refused(Refusal::Journal, "read-only journal"))?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| refused(Refusal::Journal, e))?;
        self.size += bytes.len() as u64;
        self.records.push(record.clone());
        Ok(())
    }
}
