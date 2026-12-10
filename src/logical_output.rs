//! Signed logical artifacts for caller-owned private staging outputs.
//!
//! These functions neither initialize the source journal nor enroll keys. A
//! signature authenticates content, not a transport principal or freshness.
use std::io::Write;

use crate::logical_io::{MAX_LINE_BYTES, SignedRevision};
use crate::signing::SigningIdentity;
use crate::store_replica::{FullStoreManifest, sign_revision, sign_snapshot};
use crate::{Error, Result, Store};

fn refused(reason: &str) -> Error {
    Error::InvalidValue(format!("logical output: {reason}"))
}

/// Completion descriptor for a signed, privately staged bootstrap spool.
/// Publish it only after the caller durably commits the entire spool. It does
/// not provide receiver trust; admit the exact descriptor independently.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedSnapshot {
    /// Descriptor derived from the completed single-snapshot receipt.
    pub manifest: FullStoreManifest,
    /// Existing domain-separated source signature over that descriptor.
    pub signature: String,
}

/// Stream one bounded cut, then sign its completion receipt. A failed or
/// partial output never returns a signed descriptor. Discard staging bytes on
/// any error; this function cannot retract bytes from a caller-owned writer.
///
/// # Errors
/// Zero budget, any existing snapshot refusal, signing or output failure.
pub fn snapshot(
    store: &Store,
    identity: &SigningIdentity,
    output: &mut impl Write,
    max_bytes: u64,
) -> Result<SignedSnapshot> {
    if max_bytes == 0 {
        return Err(refused(
            "snapshot requires an explicit nonzero byte ceiling",
        ));
    }
    let receipt = crate::store_stream::write_snapshot(store, output, max_bytes)?;
    let manifest =
        FullStoreManifest::new(receipt.header, receipt.sha256, receipt.rows, receipt.bytes);
    let signature = sign_snapshot(&manifest, identity)?;
    Ok(SignedSnapshot {
        manifest,
        signature,
    })
}

/// Write one complete signed journal prefix in the receiver's JSONL format.
/// Both budgets must be explicit. Encoding (including signature, JSON escaping
/// and newline) is checked before writing any bytes, since the source journal
/// cap alone does not bound the transport envelope. A prefix is never split.
/// The returned composite cursor is usable only after output is committed by
/// the caller; flush failure returns no cursor. EOF is never readiness.
///
/// # Errors
/// Invalid budgets/cursor, source journal refusal, encoding or output failure.
pub fn revision(
    store: &Store,
    identity: &SigningIdentity,
    since: i64,
    max_changes: usize,
    max_bytes: u64,
    output: &mut impl Write,
) -> Result<i64> {
    if max_changes == 0 || max_changes > 100_000 || max_bytes == 0 || max_bytes > MAX_LINE_BYTES {
        return Err(refused(
            "revision requires bounded nonzero row and byte ceilings",
        ));
    }
    let revision = crate::store_stream::read_revision(store, since, max_changes)?;
    let through = revision.through;
    let frame = SignedRevision {
        signature: sign_revision(&revision, identity)?,
        revision,
    };
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| refused("revision encoding failed"))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > max_bytes {
        return Err(refused("complete signed revision exceeds output ceiling"));
    }
    output
        .write_all(&bytes)
        .and_then(|()| output.flush())
        .map_err(|_| refused("revision output failed; discard staging bytes"))?;
    Ok(through)
}

#[cfg(test)]
#[path = "logical_output_tests.rs"]
mod tests;
