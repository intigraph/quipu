//! Bounded native input for the shared logical-store applier.
//!
//! Files and transport readers carry data, never their own trust. This adapter
//! does not create a journal, enroll keys, grant access or publish readiness.
use std::io::{BufRead, Read};

use crate::applier::{Applier, Outcome};
use crate::store_replica::{FullStoreManifest, Revision};
use crate::{Error, Result, Store};

/// Existing logical wire cap, including a record's trailing newline.
pub const MAX_LINE_BYTES: u64 = 8 * 1024 * 1024;

fn refused(reason: &str) -> Error {
    Error::InvalidValue(format!("logical input: {reason}"))
}

/// Read one complete newline-delimited record without allocating an unbounded
/// line. Transport deadlines and authentication belong to the supplying reader.
///
/// # Errors
/// IO failure, an oversized record or an unterminated final record.
pub fn read_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    Read::take(reader, MAX_LINE_BYTES + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| refused("record read failed"))?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.len() as u64 > MAX_LINE_BYTES || !line.ends_with(b"\n") {
        return Err(refused("record oversized or incomplete"));
    }
    Ok(Some(line))
}

struct Lines<R> {
    reader: R,
    remaining: u64,
    ended: bool,
}

impl<R: BufRead> Iterator for Lines<R> {
    type Item = Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.ended {
            return None;
        }
        match read_line(&mut self.reader) {
            Ok(None) => {
                self.ended = true;
                None
            }
            Ok(Some(line)) if line.len() as u64 <= self.remaining => {
                self.remaining -= line.len() as u64;
                Some(Ok(line))
            }
            Ok(Some(_)) => {
                self.ended = true;
                Some(Err(refused("spool exceeds signed byte count")))
            }
            Err(error) => {
                self.ended = true;
                Some(Err(error))
            }
        }
    }
}

/// Apply a privately staged signed spool through the existing shared applier.
/// The owner must first configure `Applier::require_logical_store` using an
/// independently admitted descriptor. No response is allowed to supply its key.
///
/// The explicit resource ceiling is checked before the applier can mutate the
/// destination. Truncation, extra bytes, broken transport and record overflow
/// reach its existing rollback path; no data-only or cursor-only publication.
///
/// # Errors
/// Invalid resource ceiling, input failure or any shared-applier refusal.
pub fn bootstrap(
    applier: &mut Applier,
    store: &mut Store,
    manifest: &FullStoreManifest,
    signature: &str,
    reader: impl BufRead,
    max_bytes: u64,
) -> Result<Outcome> {
    if max_bytes == 0 || manifest.bytes > max_bytes {
        return Err(refused("signed spool exceeds explicit resource ceiling"));
    }
    applier.bootstrap_logical_store(
        store,
        manifest,
        signature,
        Lines {
            reader,
            remaining: manifest.bytes,
            ended: false,
        },
    )
}

/// A signed complete journal prefix, including metadata-only changes. The
/// contained source key is deliberately absent: it comes from local admission.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRevision {
    /// One complete composite-cursor prefix from the source journal.
    pub revision: Revision,
    /// Signature checked by the existing shared applier under its pinned key.
    pub signature: String,
}

/// Consume at most one bounded signed revision. A clean EOF returns `None`,
/// never a freshness/ready claim. Reopening and resuming use the applier's
/// persisted composite cursor, including metadata-only progress.
///
/// # Errors
/// Malformed/oversized input, transport failure or shared-applier refusal.
pub fn revision(
    applier: &mut Applier,
    store: &mut Store,
    reader: &mut impl BufRead,
) -> Result<Option<Outcome>> {
    let Some(line) = read_line(reader)? else {
        return Ok(None);
    };
    let frame: SignedRevision =
        serde_json::from_slice(&line).map_err(|_| refused("invalid signed revision record"))?;
    applier
        .apply_logical_revision(store, &frame.revision, &frame.signature)
        .map(Some)
}

#[cfg(test)]
#[path = "logical_io_tests.rs"]
mod tests;
