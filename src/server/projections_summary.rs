//! `{"action": "summary"}` on `POST /projections`: a maintained project
//! summary (counts by several dimensions plus named counts such as "ready"),
//! answered from one read snapshot by [`quipu::Store::summarize_projection`].
//!
//! The body shares `name`, `graph`, `where`, `max_groups` and `certificate`
//! with `aggregate`. It adds `dimensions` (column names or `"key"`) and
//! `counts` (`{"<name>": {"<column>": [values...]}}`). Fields a summary does
//! not support (`graphs`, `key_in`, `since`, `until`, `group_by`) refuse
//! rather than being silently ignored.

use serde_json::Value as JsonValue;

use super::{Scoped, certificate, count};

const UNSUPPORTED: &[&str] = &["graphs", "key_in", "since", "until", "group_by", "after"];

fn bad(m: &str) -> quipu::Error {
    quipu::Error::InvalidValue(format!("summary {m}"))
}

pub(super) fn answer(
    store: &quipu::Store,
    def: &quipu::config::ProjectionConfig,
    i: &JsonValue,
) -> Result<JsonValue, quipu::Error> {
    if let Some(f) = UNSUPPORTED
        .iter()
        .find(|f| i.get(**f).is_some_and(|v| !v.is_null()))
    {
        return Err(bad(&format!("does not take {f:?}")));
    }
    let p = Scoped::parse(i)?;
    let base = p.filters();
    let dimensions: Vec<&str> = match i.get("dimensions") {
        None | Some(JsonValue::Null) => Vec::new(),
        Some(JsonValue::Array(a)) => a
            .iter()
            .map(|d| d.as_str().ok_or_else(|| bad("dimensions are column names")))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(bad("dimensions must be an array of column names")),
    };
    let mut counts: Vec<quipu::SummaryCount<'_>> = Vec::new();
    match i.get("counts") {
        None | Some(JsonValue::Null) => {}
        Some(JsonValue::Object(m)) => {
            for (name, filters) in m {
                let filters = filters
                    .as_object()
                    .ok_or_else(|| bad(&format!("count {name:?} must be a where object")))?;
                let mut parsed = Vec::with_capacity(filters.len());
                for (c, v) in filters {
                    let values = v.as_array().ok_or_else(|| {
                        bad(&format!("count {name:?}.{c} must be an array of values"))
                    })?;
                    parsed.push((c.as_str(), values.as_slice()));
                }
                counts.push((name.as_str(), parsed));
            }
        }
        Some(_) => return Err(bad("counts must be an object of name -> where")),
    }
    let cert = certificate(i)?;
    let unique: Vec<&str> = cert
        .as_ref()
        .map_or_else(Vec::new, |(_, u)| u.iter().map(String::as_str).collect());
    let q = quipu::ProjectionSummary {
        graph: p.graph,
        filters: &base,
        dimensions: &dimensions,
        counts: &counts,
        max_groups: count(i, "max_groups")?,
        certificate: cert
            .as_ref()
            .map(|(class, _)| quipu::ProjectionCertificate {
                class,
                unique: &unique,
            }),
    };
    store.summarize_projection(def, &q)
}

#[cfg(test)]
#[path = "projections_summary_tests.rs"]
mod tests;
