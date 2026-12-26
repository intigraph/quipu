//! Protected append-only coordinator evidence; never an ownership capability.
use super::refused;
use crate::Result;
use crate::store::held_lock::HeldLock;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub version: u32,
    pub set_id: String,
    pub catalog_sha256: String,
    pub preparation_sha256: String,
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
    // One stop opens the journal more than once, so each handle must let go
    // of the lock when it is dropped and not at the last close.
    file: HeldLock,
    pub records: Vec<Record>,
}

impl Journal {
    // Called only after authentication and complete preflight, while both
    // exclusive file leases are held. A torn line refuses; it is never guessed.
    #[cfg(all(feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
    pub fn open(path: &Path, binding: &Binding) -> Result<Self> {
        Self::open_mode(path, binding, true, true)
    }

    /// Reverse requires existing admission evidence, including for preview.
    pub fn existing(path: &Path, binding: &Binding, execute: bool) -> Result<Self> {
        let mut journal = Self::open_mode(path, binding, false, execute)?;
        let records = std::mem::take(&mut journal.records);
        for record in records {
            if record.set_id != binding.set_id {
                return Err(refused("coordinator set binding differs"));
            }
            journal.check(&record)?;
            journal.records.push(record);
        }
        Ok(journal)
    }

    fn open_mode(path: &Path, binding: &Binding, create: bool, execute: bool) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .append(execute)
            .create(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(refused)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(refused)?;
        let mut file = HeldLock::new(file);
        let meta = file.metadata().map_err(refused)?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o077 != 0
            || meta.len() > MAX_BYTES
            || meta.nlink() != 1
        {
            return Err(refused("journal must be a bounded owner-only regular file"));
        }
        let checked = crate::store::ownership_admission::owner_only_regular(
            path,
            "coordinator journal",
            0o077,
        )?;
        if (checked.dev(), checked.ino()) != (meta.dev(), meta.ino()) {
            return Err(refused("journal path changed"));
        }
        let mut bytes = Vec::new();
        (&mut *file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(refused)?;
        let mut records = Vec::new();
        if bytes.is_empty() {
            if !create {
                return Err(refused("existing journal binding required"));
            }
            Self::write(&mut file, binding)?;
            File::open(
                path.parent()
                    .ok_or_else(|| refused("journal parent required"))?,
            )
            .and_then(|d| d.sync_all())
            .map_err(refused)?;
        } else {
            if bytes.len() as u64 > MAX_BYTES || !bytes.ends_with(b"\n") {
                return Err(refused("journal is oversized or has a torn record"));
            }
            let mut lines = bytes[..bytes.len() - 1].split(|b| *b == b'\n');
            let have: Binding = serde_json::from_slice(lines.next().unwrap()).map_err(refused)?;
            if &have != binding {
                return Err(refused("journal binding changed"));
            }
            for line in lines {
                records.push(serde_json::from_slice(line).map_err(refused)?);
            }
        }
        Ok(Self { file, records })
    }

    fn write(file: &mut File, value: &impl Serialize) -> Result<()> {
        let mut bytes = serde_json::to_vec(value).map_err(refused)?;
        bytes.push(b'\n');
        if file.metadata().map_err(refused)?.len() + bytes.len() as u64 > MAX_BYTES {
            return Err(refused("journal byte bound exceeded"));
        }
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(refused)
    }

    pub fn append(&mut self, record: Record) -> Result<()> {
        Self::write(&mut self.file, &record)?;
        self.records.push(record);
        Ok(())
    }
}

impl Journal {
    pub(crate) fn last(&self, set: &str, graph: &str) -> Option<&Record> {
        self.records
            .iter()
            .rev()
            .find(|r| r.set_id == set && r.member_graph_iri == graph)
    }
    fn check(&self, record: &Record) -> Result<()> {
        let previous = self.last(&record.set_id, &record.member_graph_iri);
        let legal = match previous {
            None => record.step == Step::Admitted,
            Some(old) => {
                if old.owner_file_epoch != record.owner_file_epoch {
                    return Err(refused(
                        "member journal has a changed seal, epoch or unfinished forward crossing",
                    ));
                }
                matches!(
                    (old.step, record.step),
                    (Step::Admitted, Step::Fenced)
                        | (Step::Fenced, Step::Forwarded)
                        | (Step::Forwarded, Step::Published)
                        | (Step::Published, Step::Reconciling)
                        | (Step::Reconciling, Step::Reversed)
                        | (Step::Reversed, Step::Retired)
                ) && (old.step == Step::Admitted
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
            || (record.step == Step::Admitted && record.legacy_current_digest.is_some())
            || (record.step != Step::Admitted
                && (record
                    .legacy_current_digest
                    .as_ref()
                    .is_none_or(|d| d.len() != 64)
                    || !record
                        .legacy_current_digest
                        .as_deref()
                        .unwrap_or_default()
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())))
        {
            return Err(refused("invalid coordinator transition or member record"));
        }
        Ok(())
    }
}
