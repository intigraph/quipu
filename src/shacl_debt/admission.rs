//! Pure debt admission, including deferred audit events.
use super::*;

/// Evaluate focus-local pre-existing debt and return its pending audit events.
#[cfg(feature = "shacl")]
pub(crate) fn admit_preexisting_debt(
    store: &Store,
    shapes_turtle: &str,
    feedback: crate::shacl::ValidationFeedback,
    payload: &str,
    augmented: Option<&str>,
    g: i64,
    events: &mut Vec<crate::store::PendingWriteEvent>,
) -> Result<crate::shacl::ValidationFeedback> {
    let focuses: BTreeSet<String> = feedback
        .results
        .iter()
        .filter(|r| is_violation(r))
        .map(|r| r.focus_node.clone())
        .collect();
    // Only a focus the store already describes can carry debt, judged per focus:
    // a brand-new node (even one an `sh:targetNode` shape names) never can.
    let (pre_state, existing) = store_description_in_graph(store, &focuses, g)?;
    if existing.is_empty() {
        return Ok(feedback);
    }
    // ONE compiled validator for every run compared below. An anonymous shape
    // gets a fresh blank-node label per compile, and the shared cache can be
    // cleared between two calls, so the verdict being judged is re-derived from
    // the same instance as the pre-state: their source shapes are then
    // comparable, and two different anonymous shapes never share a key.
    let validator = crate::shacl::cached_validator(shapes_turtle)?;
    let baseline = validator.validate(payload.as_bytes())?;
    let mut feedback = match augmented {
        Some(doc) => repaired(baseline, &validator.validate(doc.as_bytes())?),
        None => baseline,
    };
    if feedback.conforms {
        return Ok(feedback);
    }
    let before = validator.validate(pre_state.as_bytes())?;
    let debt: BTreeSet<String> = before
        .results
        .iter()
        .filter(|r| is_violation(r) && is_focus_local(r) && existing.contains(&r.focus_node))
        .map(debt_key)
        .collect();
    if debt.is_empty() {
        return Ok(feedback);
    }

    let graph = store.graph_iri_of(g);
    for issue in &mut feedback.results {
        if !is_violation(issue)
            || !is_focus_local(issue)
            || !existing.contains(&issue.focus_node)
            || !debt.contains(&debt_key(issue))
        {
            continue;
        }
        events.push(crate::store::PendingWriteEvent {
            event_type: "shacl.debt_admitted".to_string(),
            subject: Some(issue.focus_node.clone()),
            payload: serde_json::json!({
                "shape": issue.source_shape,
                "message": issue.message,
                "component": issue.component,
                "path": issue.path,
                "graph": graph,
            }),
        });
        issue.severity = "Warning".to_string();
        issue.message = Some(format!(
            "{DEBT_MESSAGE_PREFIX}{}",
            issue.message.as_deref().unwrap_or("")
        ));
    }
    feedback.violations = feedback.results.iter().filter(|r| is_violation(r)).count();
    feedback.warnings = feedback
        .results
        .iter()
        .filter(|r| r.severity.to_ascii_lowercase().contains("warning"))
        .count();
    feedback.conforms = feedback.violations == 0;
    Ok(feedback)
}
