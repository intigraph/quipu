//! The commit half of an episode write whose resolution is already known.

use super::{
    Episode, IngestOutcome, IngestResult, ingest_episode_outcome_prepared,
    preparation::PreparedAdmission,
};
use crate::error::Result;
use crate::resolution;
use crate::store::Store;

/// Ingest an episode, returning its transaction and triple count.
/// Prefer [`ingest_episode_outcome`] when reporting whether it changed anything.
pub fn ingest_episode(
    store: &mut Store,
    episode: &Episode,
    timestamp: &str,
    base_ns: &str,
) -> Result<(i64, usize)> {
    let (tx, count, _) = ingest_episode_outcome(store, episode, timestamp, base_ns)?;
    Ok((tx, count))
}

/// Ingest an episode, distinguishing created, updated and idempotent outcomes.
pub fn ingest_episode_outcome(
    store: &mut Store,
    episode: &Episode,
    timestamp: &str,
    base_ns: &str,
) -> Result<(i64, usize, IngestOutcome)> {
    ingest_episode_outcome_prepared(store, episode, timestamp, base_ns, None)
}

/// Commit an episode whose resolution was already computed.
///
/// The second half of [`ingest_episode_with_resolution`], and the commit phase
/// of a two-phase `/episode` (aegis-xi0) once the caller has revalidated a
/// resolution read outside the writer. A strict-mode refusal still refuses
/// before anything is written.
///
/// # Errors
/// Refuses on a strict-mode match; propagates ingest failures.
pub fn ingest_episode_resolved(
    store: &mut Store,
    episode: &Episode,
    timestamp: &str,
    base_ns: &str,
    resolved: resolution::EpisodeResolution,
) -> Result<IngestResult> {
    ingest_episode_resolved_prepared(store, episode, timestamp, base_ns, resolved, None)
}

pub(crate) fn ingest_episode_resolved_prepared(
    store: &mut Store,
    episode: &Episode,
    timestamp: &str,
    base_ns: &str,
    resolved: resolution::EpisodeResolution,
    prepared: Option<PreparedAdmission>,
) -> Result<IngestResult> {
    if let Some(msg) = resolved.refusal {
        return Err(crate::error::Error::InvalidValue(msg));
    }
    let (tx_id, count, outcome) =
        ingest_episode_outcome_prepared(store, episode, timestamp, base_ns, prepared)?;
    Ok(IngestResult {
        tx_id,
        count,
        outcome,
        resolution_hints: resolved.hints,
        resolution_contentions: resolved.contentions,
    })
}
