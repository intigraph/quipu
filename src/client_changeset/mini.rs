//! A mini-Quipu's local work as one signed `quipu-changeset-v1` proposal, for
//! a mini whose home cannot be reached through the same-host owner path (a
//! remote agent). It adds no transport, credential, key or trust root: the
//! caller holds its own signing key, and home admits the result only through
//! [`super::master::admit`] under an owner-issued grant.
//!
//! The frozen base is the home member journal at the mini's cut, acquired with
//! the mini. It is checked against the mini's own registry entry (home lineage,
//! epoch, cut, pinned shapes and base digest) before anything is prepared, so a
//! base from another fork or cut refuses here as well as at home.
//!
//! The mini writer's declarations travel as carried evidence, never authority:
//! the origin transactions of every proposed insert, read with the merge
//! carriage reader and scrubbed for an outward destination (`host` and
//! `session` removed), plus a `declarations_scrubbed` statement. They ride as
//! one extra changeset header line, which the body digest and therefore the
//! signature bind; the statement digest and envelope fields are unchanged.
//! Home refuses carriage that still holds an operational key or omits the
//! statement. Deleted values' origins are not traced (they name the cut).
//! # arming: library — no HTTP route or credential enrollment is armed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{PreparedChangeSet, SignedChangeSet, digest, refuse};
use crate::share_scrub::{ShareDestination, declarations_scrubbed, refuse_unscrubbed};
use crate::{Error, Result};

#[cfg(unix)]
mod producer;
#[cfg(unix)]
pub use producer::{MiniProposal, fork_id, propose};

/// Local cursor signed together with the fork ID, cut and delta.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenHead {
    /// Registered name at home.
    pub name: String,
    /// Local mini epoch.
    pub log_epoch: String,
    /// Frozen local transaction.
    pub tx: i64,
}

/// Extract the cursor from a verified mini proposal.
pub fn frozen_head(proposal: &SignedChangeSet) -> Result<FrozenHead> {
    proposal
        .body
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("# mini-head: "))
        .and_then(|value| serde_json::from_str::<FrozenHead>(value).ok())
        .filter(|head| head.tx > 0)
        .ok_or_else(|| refuse("missing frozen mini head"))
}

/// The changeset header key carrying the scrubbed writer declarations.
pub const CARRIED_HEADER: &str = "carried-declarations";

/// One origin transaction of the mini, as carried evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedWriter {
    /// The local transaction's actor, verbatim.
    pub actor: Option<String>,
    /// The local transaction's source label, verbatim.
    pub source: Option<String>,
    /// Stored declarations after the outward scrub; `None` when unknown.
    pub declarations: Option<BTreeMap<String, String>>,
    /// `observed`, `unknown-no-row` or `unknown-no-table`, as on read.
    pub state: String,
}

/// The carried declarations and the manifest statement of what was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CarriedDeclarations {
    /// Mini transactions that wrote a proposed insert, keyed by local tx id.
    pub transactions: BTreeMap<String, CarriedWriter>,
    /// Declaration keys removed before carriage: always `["host", "session"]`.
    pub declarations_scrubbed: Vec<String>,
}

/// Bind `carried` into the body as one header line before the digest line,
/// and re-derive the body digest. The statement digest is unchanged.
///
/// # Errors
/// Refuses unscrubbed carriage, a body that already carries declarations, or
/// a body without the canonical digest line.
pub fn attach(
    mut prepared: PreparedChangeSet,
    carried: &CarriedDeclarations,
) -> Result<PreparedChangeSet> {
    check(carried)?;
    if header_value(&prepared.body)?.is_some() {
        return Err(refuse("the body already carries declarations"));
    }
    let json = serde_json::to_string(carried).map_err(|e| Error::Serialization(e.to_string()))?;
    let at = prepared
        .body
        .find("\n# digest: ")
        .ok_or_else(|| refuse("changeset body has no digest header"))?;
    prepared
        .body
        .insert_str(at + 1, &format!("# {CARRIED_HEADER}: {json}\n"));
    prepared.envelope.body_sha256 = digest(prepared.body.as_bytes());
    prepared.message()?;
    Ok(prepared)
}

/// The carried declarations a signed proposal binds, if any, after the
/// receiver half of the outward rule: unscrubbed carriage refuses.
///
/// # Errors
/// Refuses a malformed or repeated carriage header and unscrubbed carriage.
pub fn carried(proposal: &SignedChangeSet) -> Result<Option<CarriedDeclarations>> {
    let Some(json) = header_value(&proposal.body)? else {
        return Ok(None);
    };
    let carried: CarriedDeclarations =
        serde_json::from_str(json).map_err(|_| refuse("malformed carried declarations"))?;
    check(&carried)?;
    Ok(Some(carried))
}

fn check(carried: &CarriedDeclarations) -> Result<()> {
    if carried.declarations_scrubbed != declarations_scrubbed(&ShareDestination::Outward) {
        return Err(Error::PolicyDenied(
            "carried declarations must state that host and session were scrubbed".into(),
        ));
    }
    for writer in carried.transactions.values() {
        let declared = writer
            .declarations
            .as_ref()
            .map(|d| serde_json::to_value(d).map_err(|e| Error::Serialization(e.to_string())))
            .transpose()?;
        refuse_unscrubbed(false, declared.as_ref())?;
    }
    Ok(())
}

/// The carriage header's value, read from the leading comment block exactly
/// as the changeset parser reads headers.
fn header_value(body: &str) -> Result<Option<&str>> {
    let mut found = None;
    for line in body.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let Some(comment) = line.strip_prefix('#') else {
            break;
        };
        if let Some((key, value)) = comment.split_once(':')
            && key.trim() == CARRIED_HEADER
        {
            if found.is_some() {
                return Err(refuse("repeated carried declarations"));
            }
            found = Some(value.trim());
        }
    }
    Ok(found)
}
