use super::SearchConfig;
use crate::{Error, Result, schema::ROOT_GRAPH_IRI};

pub(crate) enum GraphExclusion {
    Exact,
    Prefix,
}

impl SearchConfig {
    pub(super) fn validate_graph_prefixes(&self) -> Result<()> {
        for prefix in &self.exclude_graph_prefixes {
            if prefix.is_empty() {
                return Err(Error::InvalidValue(
                    "search.exclude_graph_prefixes entries must be nonempty".into(),
                ));
            }
            if ROOT_GRAPH_IRI.starts_with(prefix) {
                return Err(Error::InvalidValue(format!(
                    "search.exclude_graph_prefixes entry {prefix:?} would exclude ROOT"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn validate_graph_exclusions(&self) -> Result<()> {
        self.validate_graph_prefixes()?;
        for iri in &self.exclude_graphs {
            oxrdf::NamedNode::new(iri)
                .map_err(|e| Error::InvalidValue(format!("invalid excluded graph IRI: {e}")))?;
        }
        Ok(())
    }

    /// Count a prefix match once even if several rules match the same graph.
    pub(crate) fn graph_exclusion(&self, iri: &str) -> Option<GraphExclusion> {
        if self
            .exclude_graph_prefixes
            .iter()
            .any(|p| iri.starts_with(p))
        {
            Some(GraphExclusion::Prefix)
        } else if self.exclude_graphs.iter().any(|g| g == iri) {
            Some(GraphExclusion::Exact)
        } else {
            None
        }
    }
}
