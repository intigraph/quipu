//! An explicit request declaration only narrows existing bearer write authority.
use crate::base::AppError;
use std::collections::BTreeSet;

pub(crate) fn normalize(value: Option<Vec<String>>) -> Result<Option<BTreeSet<String>>, AppError> {
    value
        .map(|graphs| {
            let set: BTreeSet<_> = graphs.iter().cloned().collect();
            if graphs.is_empty()
                || graphs.len() > 128
                || set.len() != graphs.len()
                || graphs
                    .iter()
                    .any(|g| g.len() > 2048 || oxigraph::model::NamedNode::new(g).is_err())
            {
                return Err(quipu::Error::InvalidValue("invalid write membership".into()).into());
            }
            Ok(set)
        })
        .transpose()
}

pub(crate) fn binding(
    id: &str,
    update: &str,
    declared: Option<&BTreeSet<String>>,
) -> Result<quipu::store::knot_completion::Binding, AppError> {
    let mut context = serde_json::json!({"update":update});
    if let Some(declared) = declared {
        context["write_membership"] = serde_json::json!(declared);
    }
    Ok(quipu::store::knot_completion::Binding::for_request(
        id.to_owned(),
        &context,
    )?)
}

/// Parse-only guard; `apply_locked` independently checks evaluated deltas pre-commit.
pub(crate) fn check_templates(text: &str, allowed: &BTreeSet<String>) -> Result<(), quipu::Error> {
    use spargebra::{
        GraphUpdateOperation,
        term::{GraphName, GraphNamePattern},
    };
    let update = spargebra::SparqlParser::new()
        .parse_update(text)
        .map_err(|_| quipu::Error::InvalidValue("unknown update write targets".into()))?;
    let named =
        |g: &GraphName| matches!(g, GraphName::NamedNode(n) if allowed.contains(n.as_str()));
    let pattern = |g: &GraphNamePattern| matches!(g, GraphNamePattern::NamedNode(n) if allowed.contains(n.as_str()));
    if update.operations.is_empty()
        || update.operations.iter().any(|op| match op {
            GraphUpdateOperation::InsertData { data } => data.iter().any(|q| !named(&q.graph_name)),
            GraphUpdateOperation::DeleteData { data } => data.iter().any(|q| !named(&q.graph_name)),
            GraphUpdateOperation::DeleteInsert {
                delete,
                insert,
                using,
                ..
            } => {
                using.is_some()
                    || delete.iter().any(|q| !pattern(&q.graph_name))
                    || insert.iter().any(|q| !pattern(&q.graph_name))
            }
            _ => true,
        })
    {
        return Err(
            quipu::Error::PolicyDenied("update outside declared write membership".into()).into(),
        );
    }
    Ok(())
}
