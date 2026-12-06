//! Episode SHACL admission and its existing post-refusal audit record.
//!
//! Keep structured shape metadata before the public error becomes prose.
use crate::{Error, Result, Store};

use super::Episode;

/// Preflight every episode shape policy against the same destination context.
pub(super) fn validate_episode(
    store: &Store,
    episode: &Episode,
    data: &str,
    timestamp: &str,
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
        validate_or_refuse(store, episode, shapes, data, timestamp, graph)?;
    }
    // Stored shapes gate episode writes as well as /knot (hq-c6s).
    // Unannotated shapes reject; emit shapes queue advisory results for the
    // write's savepoint. The existing event routing decides where they persist.
    if store.shacl_config().validate_on_write
        && let Some(stored) = store.get_combined_shapes()?
    {
        let split = crate::shacl::split_shapes_by_policy(&stored);
        validate_or_refuse(store, episode, &split.reject, data, timestamp, graph)?;
        if split.has_emit {
            let feedback = crate::shacl_context::validate_with_store_context_in_graph(
                store,
                &split.emit,
                data,
                graph,
            )?;
            crate::shacl_context::queue_emit_violations(store, &feedback);
        }
    }
    Ok(())
}

fn validate_or_refuse(
    store: &Store,
    episode: &Episode,
    shapes: &str,
    data: &str,
    timestamp: &str,
    graph: i64,
) -> Result<()> {
    let feedback =
        crate::shacl_context::validate_with_store_context_in_graph(store, shapes, data, graph)?;
    // SHACL conformance includes advisory results; admission blocks violations only.
    if !feedback.blocks() {
        return Ok(());
    }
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
