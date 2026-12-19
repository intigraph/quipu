//! Reads: containment before evaluation, relay evidence on the same snapshot.
use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::compose::{Evidence, minimum, not_covered, unavailable};
use super::manifest::{LocalSet, SetKind};
use super::write::not_authorized;
use super::{LocalEndpoint, LocalResponse};
use crate::Store;

/// Search request fields the local profile honours.
const SEARCH_FIELDS: &[&str] = &[
    "query",
    "mode",
    "limit",
    "fields",
    "require_complete",
    "verbose",
    "graph",
    "graphs",
];

fn identity() -> LocalResponse {
    LocalResponse::refuse(
        401,
        "local_identity_required",
        "missing or invalid local binding",
    )
}

fn not_contained() -> LocalResponse {
    LocalResponse::refuse(
        403,
        "scope_not_contained",
        "the query can read outside the authorized selection",
    )
}

impl LocalEndpoint {
    /// `POST /query` on the local profile: one scoped evaluation over the
    /// principal's composition. Every graph the query can read must be
    /// granted (403 `scope_not_contained` otherwise, identical for another
    /// tenant's graph and an unknown one). When the relay participates, its
    /// coverage headers describe the very snapshot evaluated, and
    /// `min_source_tx` (the `X-Quipu-Min-Source-Tx` values) must be covered.
    /// A mini-only read cannot prove a source minimum and answers 409.
    pub fn query(
        &self,
        principal: Option<&str>,
        input: &Value,
        min_source_tx: &[&str],
    ) -> LocalResponse {
        self.query_with_hooks(principal, input, min_source_tx, || {}, || {})
    }

    pub(super) fn query_with_hooks(
        &self,
        principal: Option<&str>,
        input: &Value,
        min_source_tx: &[&str],
        before_snapshot: impl FnOnce(),
        before_release: impl FnOnce(),
    ) -> LocalResponse {
        let Some(principal) = principal.filter(|p| self.manifest.knows(p)) else {
            return identity();
        };
        let minimum = match minimum(min_source_tx) {
            Ok(m) => m,
            Err(response) => return response,
        };
        let fenced = || {
            if input
                .get("graph")
                .and_then(Value::as_str)
                .is_some_and(|graph| self.grant(principal, graph).is_none())
            {
                not_authorized()
            } else {
                not_contained()
            }
        };
        if let Some(graph) = input.get("graph").and_then(Value::as_str)
            && self.grant(principal, graph).is_none()
        {
            return not_authorized();
        }
        let readable = self.readable(principal);
        let reader = match self.composed_reader(principal, before_snapshot) {
            Ok(reader) => reader,
            Err(e) => return unavailable("graph_unavailable", &e),
        };
        let selected = match crate::sparql::admitted_scope(&reader, input, &readable) {
            Ok(selected) => selected,
            Err(crate::Error::InvalidValue(error)) => {
                return LocalResponse::refuse(400, "unsupported_field", &error);
            }
            Err(_) => return not_contained(),
        };
        let relay = self.relay().filter(|r| touches(r, &selected));
        let result = reader.query_composed_snapshot(|_, _| {
            let evidence = match relay {
                Some(r) => Some(Evidence::read(
                    &reader,
                    &r.alias(),
                    r.upstream_store_id.as_deref().unwrap_or_default(),
                )?),
                None => None,
            };
            if let Some(e) = &evidence {
                self.observe_lag(e);
            }
            let response = match &evidence {
                None if minimum.is_some() => not_covered(None),
                Some(e) if e.check_minimum(minimum).is_some() => not_covered(e.cursor),
                _ => match crate::tool_query(&reader, input) {
                    Ok(mut body) => {
                        let exact = (selected.len() > 1)
                            .then(|| super::row_graphs::exact(&reader, input, &body, &selected))
                            .flatten();
                        super::provenance::annotate_query(&mut body, &selected, exact);
                        LocalResponse::ok(body)
                    }
                    Err(e) => LocalResponse::refuse(400, "invalid_query", &e.to_string()),
                },
            };
            Ok::<_, crate::Error>(match evidence {
                Some(e) => e.attach(response),
                None => response,
            })
        });
        before_release();
        // Release fence: a grant revoked while this read was evaluated
        // releases nothing, and answers as a fresh request would.
        if !self.still_granted(principal, &selected) {
            return fenced();
        }
        match result {
            Ok(Ok(response)) => response,
            Ok(Err(e)) | Err(e) => unavailable("graph_unavailable", &e),
        }
    }

    /// Record relay lag for a watermark this read observed.
    pub(crate) fn observe_lag(&self, evidence: &Evidence) {
        self.lag.observe(
            evidence.cursor,
            evidence.time.as_deref(),
            std::time::SystemTime::now(),
        );
    }

    /// `POST /search` on the local profile. Keyword search is served over
    /// exactly one owner's authorized members, with a complete index or 503
    /// `index_unknown`. Hybrid and semantic search, including an omitted mode
    /// (the default resolves to hybrid), answer 409 `main_fallback_required`
    /// with the actual mode echoed. `retry_allowed` is true only for a
    /// selection wholly inside the exportable relay slice; never any hits,
    /// keyword substitution or automatic retry.
    pub fn search(
        &self,
        principal: Option<&str>,
        input: &Value,
        min_source_tx: &[&str],
    ) -> LocalResponse {
        let Some(principal) = principal.filter(|p| self.manifest.knows(p)) else {
            return identity();
        };
        let minimum = match minimum(min_source_tx) {
            Ok(m) => m,
            Err(response) => return response,
        };
        let Some(fields) = input.as_object() else {
            return LocalResponse::refuse(400, "invalid_request", "search input must be an object");
        };
        if let Some(field) = fields.keys().find(|k| !SEARCH_FIELDS.contains(&k.as_str())) {
            return LocalResponse::refuse(
                400,
                "unsupported_field",
                &format!("local search does not accept '{field}'"),
            );
        }
        let selected = match selection(input) {
            Ok(selected) => selected,
            Err(response) => return response,
        };
        if !self.still_granted(principal, &selected) {
            return not_authorized();
        }
        let mode = input
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("hybrid");
        if mode != "keyword" {
            let exportable = self
                .relay()
                .is_some_and(|r| selected.iter().all(|g| r.members.iter().any(|m| m == g)));
            return LocalResponse::refuse(
                409,
                "main_fallback_required",
                "Vector coverage unavailable",
            )
            .with("target", json!("main"))
            .with("mode", json!(mode))
            .with("retry_allowed", json!(exportable));
        }
        let owners: BTreeSet<&str> = selected
            .iter()
            .filter_map(|g| self.manifest.set_of(g).map(|s| s.id.as_str()))
            .collect();
        let [owner] = owners.into_iter().collect::<Vec<_>>()[..] else {
            return LocalResponse::refuse(
                409,
                "multiple_owners",
                "a local keyword search covers one owner's graphs",
            );
        };
        let Some(set) = self.manifest.sets.iter().find(|s| s.id == owner) else {
            return not_authorized();
        };
        let response = if set.kind == SetKind::Relay {
            self.relay_search(set, input, minimum)
        } else if minimum.is_some() {
            return not_covered(None);
        } else if let Some(writer) = self.writers.get(&set.id) {
            // The writer's own connection: an acknowledged draft is visible.
            let store = writer.lock();
            match store.query_snapshot(|_| {
                super::open::verify_owner(&store, set, "main").map(|()| keyword(&store, input))
            }) {
                Ok(Ok(response)) => response,
                Ok(Err(e)) | Err(e) => unavailable("graph_unavailable", &e),
            }
        } else {
            return LocalResponse::refuse(503, "graph_unavailable", "the set is not open");
        };
        // Release fence, as for queries.
        if !self.still_granted(principal, &selected) {
            return not_authorized();
        }
        super::provenance::require_hit_graphs(response, &selected)
    }
}

fn touches(set: &LocalSet, selected: &BTreeSet<String>) -> bool {
    set.members.iter().any(|m| selected.contains(m))
}

/// The explicit search selection: one `graph` or a non-empty `graphs` list.
fn selection(input: &Value) -> Result<Vec<String>, LocalResponse> {
    let exact = |v: &Value| {
        v.as_str()
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .map(str::to_owned)
    };
    let graphs = match (input.get("graph"), input.get("graphs")) {
        (Some(g), None) => vec![exact(g)],
        (None, Some(Value::Array(gs))) if !gs.is_empty() => gs.iter().map(exact).collect(),
        (None, None) => {
            return Err(LocalResponse::refuse(
                400,
                "graph_required",
                "a local search names its graphs explicitly",
            ));
        }
        _ => vec![None],
    };
    graphs
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| LocalResponse::refuse(400, "ambiguous_target", "graphs must be exact IRIs"))
}

impl LocalEndpoint {
    fn relay_search(&self, set: &LocalSet, input: &Value, minimum: Option<i64>) -> LocalResponse {
        let mut store = match Store::open_read_only(&set.path.to_string_lossy()) {
            Ok(store) => store,
            Err(e) => return unavailable("graph_unavailable", &e),
        };
        super::open::keyword_only(&mut store);
        let upstream = set.upstream_store_id.as_deref().unwrap_or_default();
        let result = store.query_snapshot(|_| {
            super::open::verify_owner(&store, set, "main")?;
            let evidence = Evidence::read(&store, "main", upstream)?;
            self.observe_lag(&evidence);
            let response = if let Some(refusal) = evidence.check_minimum(minimum) {
                refusal
            } else if evidence.cursor.is_none() {
                LocalResponse::refuse(503, "index_unknown", "relay coverage is not proven")
            } else {
                keyword(&store, input)
            };
            Ok::<_, crate::Error>(evidence.attach(response))
        });
        match result {
            Ok(Ok(response)) => response,
            Ok(Err(e)) | Err(e) => unavailable("graph_unavailable", &e),
        }
    }
}

/// Serve a keyword search only over a complete, maintained index.
fn keyword(store: &Store, input: &Value) -> LocalResponse {
    if store.search_config().parallel
        || !store.attachments().is_empty()
        || !store.scoped_lexical_ready().unwrap_or(false)
    {
        return LocalResponse::refuse(503, "index_unknown", "keyword index coverage is unknown");
    }
    match crate::tool_search(store, input) {
        Ok(body) => LocalResponse::ok(body),
        Err(e) => LocalResponse::refuse(400, "invalid_search", &e.to_string()),
    }
}
