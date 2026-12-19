//! Snapshot-bound admission results. Transactional post-state guards still run.
use super::Episode;
use crate::{Result, Store};
use std::sync::Arc;

/// The exact inputs to the vocabulary check, besides the immutable episode.
/// Share the rows with SHACL evidence even when its freshness rules differ.
pub(crate) struct CheckedVocabulary {
    namespace: String,
    shapes: Vec<(String, String, String)>,
}

impl std::fmt::Debug for CheckedVocabulary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckedVocabulary").finish_non_exhaustive()
    }
}

impl CheckedVocabulary {
    pub(crate) fn check(store: &Store, episode: &Episode) -> Result<Arc<Self>> {
        let shapes = store.list_shapes()?;
        Self::enforce(store, episode, &shapes)?;
        Ok(Arc::new(Self {
            namespace: store.base_ns().to_owned(),
            shapes,
        }))
    }

    fn enforce(
        store: &Store,
        episode: &Episode,
        shapes: &[(String, String, String)],
    ) -> Result<()> {
        crate::vocabulary::enforce_episode_types_from_shapes(
            shapes,
            episode
                .nodes
                .iter()
                .filter_map(|node| node.node_type.as_deref()),
            store.base_ns(),
        )
    }

    pub(crate) fn revalidate(&self, store: &Store, episode: &Episode) -> Result<()> {
        // Shape replacement need not advance the fact transaction or timestamp.
        let current = store.list_shapes()?;
        if store.base_ns() != self.namespace || current != self.shapes {
            Self::enforce(store, episode, &current)?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for PreparedAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedAdmission").finish_non_exhaustive()
    }
}

#[cfg(feature = "shacl")]
struct Evidence {
    store: String,
    epoch: String,
    tx: i64,
    vocabulary: Arc<CheckedVocabulary>,
    validate_on_write: bool,
    reference_graphs: Option<(i64, Vec<i64>)>,
    destination: i64,
}

#[cfg(feature = "shacl")]
impl Evidence {
    fn of(store: &Store, episode: &Episode, vocabulary: Arc<CheckedVocabulary>) -> Result<Self> {
        Ok(Self {
            store: store.store_id()?,
            epoch: store.log_epoch()?,
            tx: store.latest_tx_id()?,
            vocabulary,
            validate_on_write: store.shacl_config().validate_on_write,
            reference_graphs: store.write_reference_graphs.clone(),
            destination: destination(store, episode)?,
        })
    }

    fn matches(&self, store: &Store, episode: &Episode) -> Result<bool> {
        // No cross-file watermark is claimed. A topology change always falls
        // back to the original writer-side evaluation.
        Ok(!store.has_attachments()
            && self.tx == store.latest_tx_id()?
            && self.vocabulary.namespace == store.base_ns()
            && self.validate_on_write == store.shacl_config().validate_on_write
            && self.reference_graphs == store.write_reference_graphs
            && self.destination == destination(store, episode)?
            && self.store == store.store_id()?
            && self.epoch == store.log_epoch()?
            && self.vocabulary.shapes == store.list_shapes()?)
    }
}

#[cfg(feature = "shacl")]
fn destination(store: &Store, episode: &Episode) -> Result<i64> {
    match &episode.graph {
        Some(graph) if !graph.trim().is_empty() => {
            Ok(store.lookup(graph)?.unwrap_or(crate::schema::ROOT_GRAPH))
        }
        _ => Ok(crate::schema::ROOT_GRAPH),
    }
}

/// Immutable payload plus the read-state evidence needed to reuse admission.
pub(crate) struct PreparedAdmission {
    #[cfg(feature = "shacl")]
    evidence: Evidence,
    #[cfg(feature = "shacl")]
    data: String,
    #[cfg(feature = "shacl")]
    graph: Option<String>,
    #[cfg(feature = "shacl")]
    shapes: Option<String>,
    #[cfg(feature = "shacl")]
    evaluation: super::refusals::Evaluation,
}

/// Caller pins the main-file read snapshot across resolution and preparation.
/// Attached stores retain the fully checked writer path until they have an
/// independently verified cross-file watermark.
pub(crate) fn prepare(
    store: &Store,
    episode: &Episode,
    timestamp: &str,
    base_ns: &str,
    vocabulary: Arc<CheckedVocabulary>,
) -> Result<Option<PreparedAdmission>> {
    #[cfg(feature = "shacl")]
    {
        if store.has_attachments() || super::properties::validate_nodes(&episode.nodes).is_err() {
            return Ok(None);
        }
        crate::time::check_request_deadline()?;
        let evidence = Evidence::of(store, episode, vocabulary)?;
        let hash = super::episode_content_hash(episode);
        let data = super::episode_to_turtle(episode, timestamp, base_ns, &hash);
        // Reuse the ordered rows pinned for writer revalidation. Combine only
        // if inline validation passes and stored validation is enabled.
        let evaluation = super::refusals::evaluate_with_shapes(store, episode, &data, || {
            Store::combine_shapes(&evidence.vocabulary.shapes)
        });
        crate::time::check_request_deadline()?;
        // A failed reader operation is not an admission verdict. Retry through
        // the original writer path rather than caching a connection-local error.
        if !evaluation.completed() {
            return Ok(None);
        }
        Ok(Some(PreparedAdmission {
            evidence,
            data,
            graph: episode.graph.clone(),
            shapes: episode.shapes.clone(),
            evaluation,
        }))
    }
    #[cfg(not(feature = "shacl"))]
    {
        let _ = (store, episode, timestamp, base_ns, vocabulary);
        Ok(None)
    }
}

#[cfg(feature = "shacl")]
impl PreparedAdmission {
    /// Consume only at the original admission point, after payload validation
    /// and writer authorization. A miss re-evaluates once under that writer.
    pub(super) fn apply(
        self,
        store: &Store,
        episode: &Episode,
        data: &str,
        timestamp: &str,
    ) -> Result<()> {
        let _validation =
            crate::episode_profile::phase(crate::episode_profile::Phase::ShaclValidation);
        crate::time::check_request_deadline()?;
        let current = {
            let _check =
                crate::episode_profile::phase(crate::episode_profile::Phase::ShaclPreparationCheck);
            self.data == data
                && self.graph == episode.graph
                && self.shapes == episode.shapes
                && self.evidence.matches(store, episode)?
        };
        crate::time::check_request_deadline()?;
        if current {
            self.evaluation.apply(store, episode, timestamp)
        } else {
            super::refusals::validate_episode(store, episode, data, timestamp)
        }
    }
}

#[cfg(all(test, feature = "shacl"))]
mod tests;
