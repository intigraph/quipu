//! Episode SHACL admission and its existing post-refusal audit record.
//!
//! Keep structured shape metadata before the public error becomes prose.
use crate::{Error, Result, Store};

use super::Episode;

#[cfg(test)]
thread_local! { pub(super) static EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
thread_local! { pub(super) static BEFORE_EVALUATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

/// Pure admission results. Evaluation never records a refusal or queues events.
/// A caller must establish freshness before applying these results to a write.
pub(super) struct Evaluation {
    rejection: Option<crate::shacl::ValidationFeedback>,
    emit: Option<crate::shacl::ValidationFeedback>,
    events: Vec<crate::store::PendingWriteEvent>,
    error: Option<Error>,
}

/// Preflight every episode shape policy against the same destination context.
pub(super) fn validate_episode(
    store: &Store,
    episode: &Episode,
    data: &str,
    timestamp: &str,
) -> Result<()> {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::ShaclValidation);
    evaluate(store, episode, data).apply(store, episode, timestamp)
}

fn evaluate(store: &Store, episode: &Episode, data: &str) -> Evaluation {
    evaluate_with_shapes(store, episode, data, || store.get_combined_shapes())
}

pub(super) fn evaluate_with_shapes(
    store: &Store,
    episode: &Episode,
    data: &str,
    stored_shapes: impl FnOnce() -> Result<Option<String>>,
) -> Evaluation {
    #[cfg(test)]
    EVALUATIONS.with(|count| count.set(count.get() + 1));
    #[cfg(test)]
    BEFORE_EVALUATION.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
    let mut evaluation = Evaluation {
        rejection: None,
        emit: None,
        events: Vec::new(),
        error: None,
    };
    if let Err(error) = evaluate_into(store, episode, data, &mut evaluation, stored_shapes) {
        evaluation.error = Some(error);
    }
    evaluation
}

fn evaluate_into(
    store: &Store,
    episode: &Episode,
    data: &str,
    evaluation: &mut Evaluation,
    stored_shapes: impl FnOnce() -> Result<Option<String>>,
) -> Result<()> {
    let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::ShaclValidation);
    // Resolve without interning or registering a graph before admission.
    // An unknown destination has no stored facts, so only ROOT can repair it.
    let graph = match &episode.graph {
        Some(iri) if !iri.trim().is_empty() => {
            store.lookup(iri)?.unwrap_or(crate::schema::ROOT_GRAPH)
        }
        _ => crate::schema::ROOT_GRAPH,
    };
    if let Some(shapes) = &episode.shapes {
        let feedback = crate::shacl_context::evaluate_in_graph(
            store,
            shapes,
            data,
            graph,
            &mut evaluation.events,
        )?;
        if feedback.blocks() {
            evaluation.rejection = Some(feedback);
            return Ok(());
        }
    }
    // Stored shapes gate episode writes as well as /knot (hq-c6s).
    // Unannotated shapes reject; emit shapes queue advisory results for the
    // write's savepoint. The existing event routing decides where they persist.
    if store.shacl_config().validate_on_write
        && let Some(stored) = stored_shapes()?
    {
        let split = crate::shacl::split_shapes_by_policy(&stored);
        let feedback = crate::shacl_context::evaluate_in_graph(
            store,
            &split.reject,
            data,
            graph,
            &mut evaluation.events,
        )?;
        if feedback.blocks() {
            evaluation.rejection = Some(feedback);
            return Ok(());
        }
        if split.has_emit {
            let feedback = crate::shacl_context::evaluate_in_graph(
                store,
                &split.emit,
                data,
                graph,
                &mut evaluation.events,
            )?;
            evaluation.emit = Some(feedback);
        }
    }
    Ok(())
}

impl Evaluation {
    pub(super) fn completed(&self) -> bool {
        self.error.is_none()
    }

    /// Apply only under the original writer authority and after freshness checks.
    pub(super) fn apply(self, store: &Store, episode: &Episode, timestamp: &str) -> Result<()> {
        for event in self.events {
            store.queue_write_event(event);
        }
        if let Some(error) = self.error {
            return Err(error);
        }
        if let Some(feedback) = self.rejection {
            return refuse(store, episode, &feedback, timestamp);
        }
        if let Some(feedback) = self.emit {
            crate::shacl_context::queue_emit_violations(store, &feedback);
        }
        Ok(())
    }
}

fn refuse(
    store: &Store,
    episode: &Episode,
    feedback: &crate::shacl::ValidationFeedback,
    timestamp: &str,
) -> Result<()> {
    let messages: Vec<_> = feedback
        .results
        .iter()
        .map(|r| {
            format!(
                "{}: {} ({})",
                r.severity,
                r.message.as_deref().unwrap_or("no message"),
                r.focus_node
            )
        })
        .collect();
    let refusal = crate::store::events::PendingRefusal {
        gate: "shacl",
        reason_code: "shacl",
        shape: crate::metrics::refusals::shape_id(
            feedback
                .results
                .iter()
                .filter(|r| r.severity.eq_ignore_ascii_case("violation"))
                .map(|r| r.source_shape.as_deref()),
        ),
        reason: format!(
            "SHACL validation failed: {} violation(s): {}",
            feedback.violations,
            messages
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ),
        refused_datums: episode.nodes.len() + episode.edges.len(),
    };
    // As before: before the transaction; operational validation errors above
    // are not gate verdicts. No body is recorded and the original error survives.
    store.record_refusal(
        &refusal,
        episode
            .graph
            .as_deref()
            .filter(|g| !g.trim().is_empty())
            .unwrap_or(crate::schema::ROOT_GRAPH_IRI),
        episode.source.as_deref(),
        Some(&format!("episode:{}", episode.name)),
        timestamp,
    );
    Err(Error::ValidationFailed {
        violations: feedback.violations,
        messages,
    })
}

#[cfg(test)]
#[path = "refusals_tests.rs"]
mod tests;
