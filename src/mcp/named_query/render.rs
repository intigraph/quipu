//! Turning a named-query request into SPARQL text, without running it.
use std::collections::BTreeMap;

use serde_json::Value as JsonValue;

use super::{CATALOG, json_to_param_str};
use crate::error::{Error, Result};
use crate::sparql::template::Intended;
use crate::store::Store;

/// A named-query request rendered but not run: the SPARQL text and the stored
/// query's own dataset.
pub struct RenderedQuery<'a> {
    /// The requested name.
    pub name: &'a str,
    /// The query text with the caller's parameters bound.
    pub sparql: String,
    /// The dataset a stored query reads when the caller names no graph.
    pub dataset: Option<String>,
}

/// Render a named query without running it. `None` is the catalog listing.
///
/// The text is checked: no parameter value is anything but a value in it.
///
/// # Errors
/// An unknown name, a parameter the query refuses, or a value that would change
/// the query itself.
pub fn render_named_query<'a>(
    store: &Store,
    input: &'a JsonValue,
) -> Result<Option<RenderedQuery<'a>>> {
    Ok(bind_named_query(store, input)?.map(|(rendered, _)| rendered))
}

/// [`render_named_query`], with what the text was checked against, for a caller
/// that writes the query anew.
pub(super) fn bind_named_query<'a>(
    store: &Store,
    input: &'a JsonValue,
) -> Result<Option<(RenderedQuery<'a>, Intended)>> {
    let name = match input.get("name").and_then(JsonValue::as_str) {
        Some(name) if name != "list" => name,
        _ => return Ok(None),
    };

    // Collect caller params into a string map for rendering.
    let mut args: BTreeMap<String, String> = BTreeMap::new();
    if let Some(obj) = input.get("params").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = json_to_param_str(v) {
                args.insert(k.clone(), s);
            } else {
                return Err(Error::InvalidValue(format!(
                    "param '{k}': unsupported value type"
                )));
            }
        }
    }

    // COMPILED-IN FIRST, then the stored registry (#79). Deliberate: a stored
    // query cannot shadow a builtin, so loading a pack can never silently
    // change what an existing name does.
    let (bound, dataset) = match CATALOG.iter().find(|q| q.name == name) {
        Some(builtin) => (builtin.bind(&args)?, None),
        None => {
            let stored = store.query_get(name)?.ok_or_else(|| {
                Error::InvalidValue(format!(
                    "unknown named query '{name}'; call quipu_ask with no name to list available queries"
                ))
            })?;
            (stored.bind(&args)?, stored.dataset.clone())
        }
    };
    let rendered = RenderedQuery {
        name,
        sparql: bound.text,
        dataset,
    };
    Ok(Some((rendered, bound.intended)))
}
