//! Plan the rendered template and its default scope together. Only logical
//! names cross the boundary between the registry and the attached view.
use super::*;
use crate::graph_catalog::GraphSetCatalog;
use crate::sparql::dataset_plan::{self, DatasetPlan};
use crate::sparql::template::{Intended, dataset_mut};
use spargebra::{algebra::QueryDataset, term::NamedNode};
use std::collections::BTreeSet;

/// A routed named read. Its default graph IDs must be resolved on the cut.
pub struct NamedRead {
    name: String,
    original: String,
    text: String,
    defaults: Option<Vec<String>>,
    graphs: BTreeSet<String>,
}

impl NamedRead {
    /// Plan in the same registry snapshot that will serve any local answer.
    pub fn plan(
        store: &Store,
        input: &JsonValue,
        catalog: &GraphSetCatalog,
        limit: usize,
    ) -> Result<Option<Self>> {
        let Some((rendered, intended)) = render::bind_named_query(store, input)? else {
            return Ok(None);
        };
        let name = rendered.name;
        Self::prepare(store, input, catalog, limit, rendered, &intended).map_err(
            |error| match error {
                Error::InvalidValue(reason) => {
                    Error::InvalidValue(format!("named query '{name}': {reason}"))
                }
                other => other,
            },
        )
    }

    fn prepare(
        store: &Store,
        input: &JsonValue,
        catalog: &GraphSetCatalog,
        limit: usize,
        rendered: RenderedQuery<'_>,
        intended: &Intended,
    ) -> Result<Option<Self>> {
        scope::resolve(store, input, rendered.dataset.as_deref())?;
        let original = rendered.sparql;
        let mut parsed = crate::sparql_structure::parse_query(sparql::sparql_parser(), &original)?
            .map_err(|e| crate::sparql_structure::query_error(&original, &e))?;
        let dataset = dataset_mut(&mut parsed);
        let mut defaults = None;
        let mut expanded = false;
        if let Some(ds) = dataset {
            for nodes in std::iter::once(&mut ds.default).chain(ds.named.iter_mut()) {
                let mut members = Vec::new();
                for node in nodes.drain(..) {
                    if store.is_dataset(node.as_str())? {
                        expanded = true;
                        members.extend(dataset_nodes(store, node.as_str())?);
                    } else {
                        members.push(node);
                    }
                }
                *nodes = members;
            }
        } else if let Some(iri) = input
            .get("graph")
            .and_then(JsonValue::as_str)
            .or(rendered.dataset.as_deref())
        {
            let nodes =
                if store.is_dataset(iri)? || input.get("graph").is_none_or(JsonValue::is_null) {
                    dataset_nodes(store, iri)?
                } else {
                    vec![NamedNode::new(iri).map_err(|e| Error::InvalidValue(e.to_string()))?]
                };
            // Only the planner sees this synthetic FROM. A graph override
            // changes the default without closing the named graph set.
            defaults = Some(nodes.iter().map(|node| node.as_str().to_owned()).collect());
            *dataset = Some(QueryDataset {
                default: nodes,
                named: None,
            });
        }
        let DatasetPlan::Composed { graphs } = dataset_plan::plan(&parsed, catalog, limit)? else {
            return Ok(None);
        };
        let text = if expanded {
            let text = parsed.to_string();
            intended.check_rewritten(&text, dataset_mut(&mut parsed).as_ref())?;
            text
        } else {
            original.clone()
        };
        Ok(Some(Self {
            name: rendered.name.into(),
            original,
            text,
            defaults,
            graphs,
        }))
    }

    /// Executable text and exact coverage for the central reader.
    pub fn selection(&self) -> (&str, &BTreeSet<String>) {
        (&self.text, &self.graphs)
    }

    pub(crate) fn evaluate(&self, store: &Store) -> Result<JsonValue> {
        let mut ctx = sparql::TemporalContext::default();
        if let Some(defaults) = &self.defaults {
            let mut ids = Vec::new();
            for iri in defaults {
                if iri == crate::schema::ROOT_GRAPH_IRI {
                    ids.push(crate::schema::ROOT_GRAPH);
                } else {
                    ids.extend(store.lookup_all(iri)?);
                }
            }
            ctx.graph = sparql::GraphScope::Default(ids);
        }
        let result = sparql::query_temporal(store, &self.text, &ctx)?;
        Ok(rows(store, &self.name, &self.original, &result))
    }
}

fn dataset_nodes(store: &Store, name: &str) -> Result<Vec<NamedNode>> {
    store
        .dataset_members(name)?
        .into_iter()
        .map(|m| NamedNode::new(m.graph_iri).map_err(|e| Error::InvalidValue(e.to_string())))
        .collect()
}
