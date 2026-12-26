//! Explicit graph selection shared by lexical and semantic search.
use crate::{Error, Result, Store};
use rusqlite::OptionalExtension;
use serde_json::Value;

pub(crate) struct GraphScope {
    pub ids: Vec<i64>,
    pub explicit: bool,
    pub all: bool,
    prefix_excluded: usize,
    /// Moved graphs and unindexed archives omitted from this selection.
    omitted: crate::moved_graphs::LeftOut,
}

mod breadth;
mod current;
pub(crate) use current::{initialize_members, suspend_members};
#[cfg(test)]
mod default_tests;
#[cfg(test)]
mod lazy_membership_tests;
#[cfg(test)]
mod membership_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod migration_tests;
#[cfg(test)]
mod seek_tests;
#[cfg(test)]
mod tests;

impl GraphScope {
    /// Scope for semantic, hybrid and anchored search: a named graph needs
    /// `[quipu.search] named_graphs`, because their named-only vectors must be
    /// prepared by bounded backfill first.
    pub fn parse(store: &Store, input: &Value) -> Result<Self> {
        let scope = Self::parse_any(store, input)?;
        if scope.ids.iter().any(|id| *id != 0) && !store.search_config().named_graphs {
            return Err(Error::InvalidValue("named graph semantic search is disabled ([quipu.search] named_graphs = false); selected scope includes named graphs; prepare bounded backfill before enabling, or explicitly select graph urn:quipu:graph:root for ROOT-only coverage".into()));
        }
        Ok(scope)
    }

    /// Scope for keyword search. The lexical index records every assertion's
    /// graph, and keyword search already refuses until that index is complete,
    /// so an explicit graph needs no embedding preparation and no
    /// `named_graphs` (aegis-rcz5ib.10).
    pub fn parse_keyword(store: &Store, input: &Value) -> Result<Self> {
        Self::parse_any(store, input)
    }

    fn parse_any(store: &Store, input: &Value) -> Result<Self> {
        let graph = input.get("graph").filter(|v| !v.is_null());
        let graphs = input.get("graphs");
        let all = match input.get("all_graphs") {
            None => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => return Err(Error::InvalidValue("all_graphs must be boolean".into())),
        };
        if usize::from(graph.is_some()) + usize::from(graphs.is_some()) + usize::from(all) > 1 {
            return Err(Error::InvalidValue(
                "choose graph, graphs, or all_graphs, not multiple selectors".into(),
            ));
        }
        let mut ids = vec![0];
        let selected = graph.is_some() || graphs.is_some() || all;
        let default = store.default_search_graph_scope()?.0;
        let default_list = default == "list" && !selected;
        let default_all = match default {
            "all" => !selected,
            "root" | "list" => false,
            _ => {
                return Err(Error::InvalidValue(
                    "search.default_graph_scope must be all or root".into(),
                ));
            }
        };
        let explicit = selected;
        let all = all || default_all || graph.and_then(Value::as_str) == Some("all");
        if all {
            ids.extend(store.all_named_graph_ids()?);
        } else if default_list {
            let unregistered;
            (ids, unregistered) = Self::configured_default(store)?;
            if ids.is_empty()
                && store.graph_stores.is_empty()
                && unregistered.len() == store.search_config().default_graphs.len()
            {
                return Err(Error::InvalidValue(
                    "no search.default_graphs entry is a registered graph; search refuses rather than searching ROOT".into(),
                ));
            }
        } else if explicit {
            let iris = match (graph, graphs) {
                (Some(Value::String(iri)), None) => vec![iri.as_str()],
                (None, Some(Value::Array(iris))) if !iris.is_empty() => iris
                    .iter()
                    .map(|v| {
                        v.as_str().ok_or_else(|| {
                            Error::InvalidValue("graphs entries must be IRI strings".into())
                        })
                    })
                    .collect::<Result<Vec<_>>>()?,
                _ => {
                    return Err(Error::InvalidValue(
                        "graph must be an IRI string; graphs must be a nonempty IRI array".into(),
                    ));
                }
            };
            ids = iris
                .into_iter()
                .map(|iri| {
                    oxrdf::NamedNode::new(iri)
                        .map_err(|e| Error::InvalidValue(format!("invalid graph IRI: {e}")))?;
                    if iri == crate::schema::ROOT_GRAPH_IRI {
                        return Ok(vec![0]);
                    }
                    crate::moved_graphs::refuse_named(store, iri)?;
                    let ids = Self::registered_ids(store, iri)?;
                    if ids.is_empty() {
                        return Err(Error::InvalidValue(format!(
                            "unknown graph: {iri}; search refuses rather than searching ROOT"
                        )));
                    }
                    Ok(ids)
                })
                .collect::<Result<Vec<Vec<i64>>>>()?
                .into_iter()
                .flatten()
                .collect();
        }
        if !selected {
            for owner in &store.graph_stores {
                ids.extend(Self::registered_ids(store, &owner.graph)?);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        let config = store.search_config();
        config.validate_graph_exclusions()?;
        let mut prefix_excluded = 0;
        if !config.exclude_graphs.is_empty() || !config.exclude_graph_prefixes.is_empty() {
            ids.retain(
                |id| match config.graph_exclusion(&store.graph_display_name(*id)) {
                    Some(crate::config::GraphExclusion::Prefix) => {
                        prefix_excluded += 1;
                        false
                    }
                    Some(crate::config::GraphExclusion::Exact) => false,
                    None => true,
                },
            );
        }
        let omitted = crate::moved_graphs::LeftOut::take(store, input, &mut ids, |graph| {
            // `all` never includes an inferred companion; a list may name one.
            (all && !crate::store::inferred::is_inferred_graph_iri(graph))
                || (default_list && config.default_graphs.iter().any(|iri| iri == graph))
                || (!selected && store.graph_stores.iter().any(|s| s.graph == graph))
        })?;
        if ids.is_empty() {
            return Err(Error::InvalidValue(
                "search graph scope is empty after configured exclusions".into(),
            ));
        }
        let explicit = explicit || ((default_all || default_list) && ids.as_slice() != [0]);
        let all = all && ids.as_slice() != [0];
        Ok(Self {
            ids,
            explicit,
            all,
            prefix_excluded,
            omitted,
        })
    }

    // Search scopes are read composition scopes. Unlike write-side lookup,
    // an IRI can name a registered graph in any attached dictionary.
    fn registered_ids(store: &Store, iri: &str) -> Result<Vec<i64>> {
        let mut ids = Vec::new();
        for id in store.lookup_all(iri)? {
            if store
                .conn
                .query_row("SELECT g FROM graphs WHERE g=?1", [id], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?
                .is_some()
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Registered ids for `[quipu.search] default_graphs`, plus the listed IRIs
    /// that are not registered yet. An unregistered graph holds no facts, so
    /// skipping it loses nothing; coverage names it instead of refusing every
    /// omitted-scope search until its first write.
    fn configured_default(store: &Store) -> Result<(Vec<i64>, Vec<String>)> {
        let (mut ids, mut unregistered) = (Vec::new(), Vec::new());
        for iri in &store.search_config().default_graphs {
            oxrdf::NamedNode::new(iri)
                .map_err(|e| Error::InvalidValue(format!("invalid default graph IRI: {e}")))?;
            if iri == crate::schema::ROOT_GRAPH_IRI {
                ids.push(0);
            } else {
                let registered = Self::registered_ids(store, iri)?;
                let moved = store.search_config().moved_graphs.contains(iri);
                if registered.is_empty() && !moved {
                    unregistered.push(iri.clone());
                }
                ids.extend(registered);
            }
        }
        Ok((ids, unregistered))
    }

    pub fn coverage(&self, store: &Store, input: &Value) -> Value {
        let (default, default_source) = store
            .default_search_graph_scope()
            .unwrap_or(("unavailable", "unavailable"));
        let selected = input.get("graph").is_some_and(|v| !v.is_null())
            || input.get("graphs").is_some()
            || input.get("all_graphs") == Some(&Value::Bool(true));
        let unregistered = if default == "list" {
            Self::configured_default(store).map_or_default(|(_, missing)| missing)
        } else {
            Vec::new()
        };
        let mut coverage = serde_json::json!({
            "selection": if selected { "explicit" } else { "default" },
            "default_graphs": store.search_config().default_graphs,
            "default_graphs_unregistered": unregistered,
            "default": default,
            "default_source": default_source,
            "graphs": self.ids.iter().map(|id| store.graph_display_name(*id)).collect::<Vec<_>>(),
            "excluded_graphs": store.search_config().exclude_graphs,
            "excluded_graph_prefixes": store.search_config().exclude_graph_prefixes,
            "prefix_excluded": self.prefix_excluded,
            "named_vectors_enabled": store.search_config().named_graphs,
            "index_completeness": "not_certified",
            "remote_endpoints": "not_searched"
        });
        if !self.omitted.moved.is_empty() {
            coverage["complete"] = Value::Bool(false);
            coverage["moved_graphs"] = serde_json::json!(self.omitted.moved);
        }
        if !self.omitted.frozen.is_empty() {
            coverage["complete"] = Value::Bool(false);
            coverage["frozen_graphs"] = serde_json::json!(self.omitted.frozen);
        }
        coverage
    }

    pub fn matching(&self, store: &Store, entity: i64, at: Option<&str>) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        for id in &self.ids {
            if Self::has_fact(store, entity, *id, at)? {
                out.push(*id);
            }
        }
        Ok(out)
    }

    /// Check candidates lazily for broad unions rather than materializing all
    /// subjects in the store on every ordinary search. Exclusions and temporal
    /// membership still apply, including when only historical vectors remain.
    pub fn contains(&self, store: &Store, entity: i64, at: Option<&str>) -> Result<bool> {
        for id in &self.ids {
            if Self::has_fact(store, entity, *id, at)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_fact(store: &Store, entity: i64, graph: i64, at: Option<&str>) -> Result<bool> {
        // Keep current visibility literal so SQLite can use idx_current_gea.
        // A parameterized current/as-of OR hides the partial-index predicate
        // and visits every historical row, even for ordinary current search.
        let sql = if at.is_some() {
            "SELECT EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g=?2 AND op=1 AND valid_from<=?3 AND (valid_to IS NULL OR valid_to>?3))"
        } else {
            "SELECT EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g=?2 AND op=1 AND valid_to IS NULL)"
        };
        // Breadth sampling, candidate checks and hydration repeat this
        // predicate. Reuse the plan, binding fresh values on every probe.
        let mut stmt = store.conn.prepare_cached(sql)?;
        Ok(if let Some(at) = at {
            stmt.query_row(rusqlite::params![entity, graph, at], |r| r.get(0))?
        } else {
            stmt.query_row(rusqlite::params![entity, graph], |r| r.get(0))?
        })
    }

    pub fn entities(
        &self,
        store: &Store,
        at: Option<&str>,
    ) -> Result<std::collections::HashSet<i64>> {
        let _trace = crate::search_trace::phase(crate::search_trace::Phase::GraphMembership);
        if at.is_none()
            && let Some(entities) = self.indexed_entities(store)?
        {
            return Ok(entities);
        }
        let mut out = std::collections::HashSet::new();
        for id in &self.ids {
            let sql = if at.is_some() {
                "SELECT DISTINCT e FROM facts WHERE g=?1 AND op=1 AND valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2)"
            } else {
                // Seek past all assertions of the previous subject. DISTINCT
                // otherwise walks every live fact, even through a covering
                // index, so assertion-heavy planes pay per fact per request.
                "WITH RECURSIVE members(e) AS (
                   SELECT (SELECT e FROM facts WHERE g=?1 AND op=1 AND valid_to IS NULL ORDER BY e LIMIT 1)
                   UNION ALL
                   SELECT (SELECT e FROM facts WHERE g=?1 AND op=1 AND valid_to IS NULL AND e>members.e ORDER BY e LIMIT 1)
                   FROM members WHERE e IS NOT NULL
                 ) SELECT e FROM members WHERE e IS NOT NULL"
            };
            let mut stmt = store.conn.prepare(sql)?;
            let read = |r: &rusqlite::Row<'_>| r.get::<_, i64>(0);
            let rows = if let Some(at) = at {
                stmt.query_map(rusqlite::params![id, at], read)?
            } else {
                stmt.query_map(rusqlite::params![id], read)?
            };
            for entity in rows {
                out.insert(entity?);
            }
        }
        Ok(out)
    }

    pub fn names(&self, store: &Store, entity: i64, at: Option<&str>) -> Result<Vec<String>> {
        Ok(self
            .matching(store, entity, at)?
            .into_iter()
            .map(|id| store.graph_display_name(id))
            .collect())
    }

    pub fn patterns(&self, store: &Store, body: &str) -> Result<String> {
        self.ids
            .iter()
            .map(|id| {
                if *id == 0 {
                    Ok(format!("{{ {body} }}"))
                } else {
                    let iri = store.graph_display_name(*id);
                    let node = oxrdf::NamedNode::new(iri)
                        .map_err(|e| Error::InvalidValue(format!("invalid graph IRI: {e}")))?;
                    Ok(format!("{{ GRAPH {node} {{ {body} }} }}"))
                }
            })
            .collect::<Result<Vec<_>>>()
            .map(|parts| parts.join(" UNION "))
    }
}

/// Exact graph membership for one ranked candidate walk.
///
/// Probes are index lookups, so a walk that fills its quota early never pays
/// for the whole graph. A walk that keeps missing (a small graph inside a large
/// store) switches to the materialized subject set after a bounded number of
/// probes. Both answer the same predicate, so results do not depend on which
/// one ran.
pub(crate) struct Membership<'s> {
    scope: &'s GraphScope,
    at: Option<&'s str>,
    probes: usize,
    probe_time: std::time::Duration,
    entities: Option<std::collections::HashSet<i64>>,
}

/// Candidates probed individually before membership is materialized.
pub(crate) const MEMBERSHIP_PROBES: usize = 4096;

impl GraphScope {
    pub fn membership<'s>(&'s self, at: Option<&'s str>) -> Membership<'s> {
        Membership {
            scope: self,
            at,
            probes: 0,
            probe_time: std::time::Duration::ZERO,
            entities: None,
        }
    }
}

impl Membership<'_> {
    pub fn contains(&mut self, store: &Store, entity: i64) -> Result<bool> {
        if self.entities.is_none() && self.probes >= MEMBERSHIP_PROBES {
            self.entities = Some(self.scope.entities(store, self.at)?);
        }
        if let Some(entities) = &self.entities {
            return Ok(entities.contains(&entity) && self.scope.contains(store, entity, self.at)?);
        }
        self.probes += 1;
        let started = crate::time::Stopwatch::start();
        let found = self.scope.contains(store, entity, self.at);
        self.probe_time += started.elapsed();
        found
    }

    /// Whether the walk fell back to the materialized subject set.
    #[cfg(test)]
    pub fn materialized(&self) -> bool {
        self.entities.is_some()
    }
}

impl Drop for Membership<'_> {
    fn drop(&mut self) {
        // Materialization records its own trace; this adds the probes.
        if self.probes > 0 {
            crate::search_trace::add_work(
                crate::search_trace::Phase::GraphMembership,
                self.probe_time,
            );
        }
    }
}
