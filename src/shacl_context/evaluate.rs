//! Pure context evaluation; effects are returned to the caller.
use super::*;

/// Evaluate against a read snapshot, returning debt effects to the writer.
#[cfg(feature = "shacl")]
pub(crate) fn evaluate_in_graph(
    store: &Store,
    shapes_turtle: &str,
    data_turtle: &str,
    g: i64,
    events: &mut Vec<crate::store::PendingWriteEvent>,
) -> Result<crate::shacl::ValidationFeedback> {
    // Pass 1: the payload alone. This is the OLD behaviour and the ceiling on
    // what may be reported.
    let baseline = crate::shacl::validate_shapes(shapes_turtle, data_turtle)?;
    if baseline.conforms {
        // Fast path: nothing to repair, and no second validation is paid for.
        return Ok(baseline);
    }

    let scope = scope_of(data_turtle)?;
    // Two repairs, deliberately additive and deliberately different in kind:
    //   - TYPES for nodes the payload merely REFERENCES:
    //     fixes `sh:class` on a value whose type lives in the store.
    //   - REQUIRED PROPERTIES on the payload's own SUBJECTS:
    //     fixes an incremental write being refused for a floor the store
    //     already satisfies. Objects of a `sh:targetObjectsOf` predicate are
    //     focus nodes too: an edge-only write to a stored,
    //     valid node must see that node's required properties.
    // Both are bounded, and neither can add a violation — `repaired` subtracts.
    let mut context = store_type_context_in_graph(store, &scope.untyped_references, g)?;
    let mut focuses = scope.subjects.clone();
    let paths = paths::get(shapes_turtle)?;
    for predicate in &paths.objects {
        focuses.extend(scope.objects.get(predicate).into_iter().flatten().cloned());
    }
    context.push_str(&store_property_context_in_graph(
        store,
        &focuses,
        &paths.required,
        g,
    )?);
    if context.is_empty() {
        // Nothing to repair with; a node in pre-existing debt lands here, since
        // it lacks the very values the repair would add.
        return admit_preexisting_debt(
            store,
            shapes_turtle,
            baseline,
            data_turtle,
            None,
            g,
            events,
        );
    }

    // Pass 2: the same payload with the store's type triples. Turtle and
    // N-Triples concatenate cleanly, and the context is written in full-IRI
    // form precisely so it cannot depend on the payload's prefixes.
    let augmented_doc = format!("{data_turtle}\n{context}");
    let augmented = crate::shacl::validate_shapes(shapes_turtle, &augmented_doc)?;
    let feedback = repaired(baseline, &augmented);
    if feedback.conforms {
        return Ok(feedback);
    }
    admit_preexisting_debt(
        store,
        shapes_turtle,
        feedback,
        data_turtle,
        Some(&augmented_doc),
        g,
        events,
    )
}
