use super::*;

/// Read only display labels in the same scope as the entity text. Never follow
/// another edge or include the referenced entity's comments or other literals.
pub(super) fn display_label(
    store: &Store,
    entity: i64,
    graph: Option<i64>,
    label_predicate: Option<i64>,
    excluded: &BTreeSet<i64>,
    at: Option<&str>,
    capture: &mut dyn FnMut(&crate::Fact),
) -> Result<Option<String>> {
    let Some(predicate) = label_predicate.filter(|id| !excluded.contains(id)) else {
        return Ok(None);
    };
    let facts = match (graph, at) {
        (Some(0), Some(time)) => text_facts::historical_root(store, entity, time)?,
        (Some(graph), _) => store.entity_facts_in_graph(entity, graph)?,
        (None, _) => store.entity_facts_in_named_graphs(entity)?,
    };
    Ok(facts
        .into_iter()
        .filter_map(|fact| {
            if fact.attribute != predicate {
                return None;
            }
            let (Value::Str(label) | Value::Lang { lexical: label, .. }) = &fact.value else {
                return None;
            };
            if label.trim().is_empty() {
                return None;
            }
            let label = label.clone();
            Some((fact.tx, label, fact))
        })
        .max_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)))
        .map(|(_, label, fact)| {
            capture(&fact);
            label
        }))
}
