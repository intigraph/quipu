//! Reads the legacy file is about to answer that would omit routed graphs.
//!
//! The planner sees graph names. A registered dataset hides them: the legacy
//! evaluator expands it to members, and a routed member has no facts there.
//! `/ask` hides them behind a query name.
use super::*;

/// The first routed graph among `iri`'s members, when it names a dataset.
fn routed_member(
    serving: &Serving,
    store: &quipu::Store,
    iri: &str,
) -> quipu::Result<Option<String>> {
    if serving.dataset.catalog().member_is_routed(iri).is_some() || !store.is_dataset(iri)? {
        return Ok(None);
    }
    Ok(store
        .dataset_members(iri)?
        .into_iter()
        .map(|member| member.graph_iri)
        .find(|g| serving.dataset.catalog().member_is_routed(g) == Some(true)))
}

/// Refuse a legacy-planned query whose `FROM`, `FROM NAMED` or `graph` names a
/// dataset with a routed member.
pub(crate) fn refuse_routed_datasets(
    serving: &Serving,
    store: &quipu::Store,
    input: &JsonValue,
) -> quipu::Result<()> {
    use spargebra::Query;
    let mut names: Vec<String> = Vec::new();
    names.extend(
        input
            .get("graph")
            .and_then(JsonValue::as_str)
            .map(Into::into),
    );
    if let Some(text) = input.get("query").and_then(JsonValue::as_str)
        // A text that does not parse is the evaluator's error to report.
        && let Ok(Ok(
            Query::Select { dataset, .. }
            | Query::Ask { dataset, .. }
            | Query::Construct { dataset, .. }
            | Query::Describe { dataset, .. },
        )) = quipu::sparql_structure::parse_query(quipu::sparql::sparql_parser(), text)
        && let Some(dataset) = dataset
    {
        let named = dataset.named.iter().flatten();
        names.extend(
            dataset
                .default
                .iter()
                .chain(named)
                .map(|g| g.as_str().into()),
        );
    }
    for name in names {
        if let Some(graph) = routed_member(serving, store, &name)? {
            return Err(quipu::Error::InvalidValue(format!(
                "dataset {name} includes {graph}, which is stored in a routed owner file; \
                 name its graphs with FROM or FROM NAMED"
            )));
        }
    }
    Ok(())
}

/// Refuse a named query that reads a routed graph: `/ask` has only the legacy
/// file, where that graph is empty.
pub(crate) fn refuse_routed_ask(
    serving: &Serving,
    store: &quipu::Store,
    input: &JsonValue,
) -> Result<(), AppError> {
    let Some(rendered) = quipu::render_named_query(store, input)? else {
        return Ok(());
    };
    let mut scoped = json!({"query": rendered.sparql});
    if let Some(graph) = input
        .get("graph")
        .and_then(JsonValue::as_str)
        .or(rendered.dataset.as_deref())
    {
        scoped["graph"] = json!(graph);
    }
    if plan(serving, &scoped)?.is_none() {
        return Ok(refuse_routed_datasets(serving, store, &scoped)?);
    }
    Err(quipu::Error::InvalidValue(format!(
        "named query '{}' can read graphs stored in routed owner files, which /ask does \
         not read; send its SPARQL to /query with FROM, FROM NAMED or GRAPH <iri>",
        rendered.name
    ))
    .into())
}
