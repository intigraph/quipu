use super::*;

/// Read only display labels in the same scope as the entity text. Never follow
/// another edge or include the referenced entity's comments or other literals.
pub(super) fn display_label(
    store: &Store,
    entity: i64,
    graph: Option<i64>,
    label_predicate: Option<i64>,
    excluded: &BTreeSet<i64>,
) -> Result<Option<String>> {
    let Some(predicate) = label_predicate.filter(|id| !excluded.contains(id)) else {
        return Ok(None);
    };
    let facts = match graph {
        Some(graph) => store.entity_facts_in_graph(entity, graph)?,
        None => store.entity_facts_in_named_graphs(entity)?,
    };
    Ok(facts
        .into_iter()
        .filter_map(|fact| {
            if fact.attribute != predicate {
                return None;
            }
            let label = match fact.value {
                Value::Str(label) | Value::Lang { lexical: label, .. } => label,
                _ => return None,
            };
            (!label.trim().is_empty()).then_some((fact.tx, label))
        })
        .max()
        .map(|(_, label)| label))
}
