//! Which stored facts one focus loads into the post-state SHACL context.
//!
//! The per-focus reach plan (`shacl_focus_reach`) says what the shapes
//! selected by each target read. Here a focus is matched against those
//! targets in the post-state (types and their superclasses, its own edges,
//! the edges pointing at it) and loads only the union of the matched reaches
//! and the shared value-level reach. Anything that cannot be matched or
//! bounded falls back to exactly what the global plan loads.

use std::collections::BTreeSet;

use rusqlite::OptionalExtension as _;

use super::Store;
use super::shacl_poststate::CONTEXT_NODE_BUDGET;
use crate::Result;
use crate::shacl::focus_reach::Reach;
use crate::shacl::write_paths::CardinalityPlan;

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const SUBCLASS_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";

/// Which focus context a test forces: differential tests and the hot-node
/// bench compare per-focus narrowing with the global plan and the full load.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusMode {
    PerFocus,
    Global,
    Full,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FOCUS_MODE: std::cell::Cell<FocusMode> =
        const { std::cell::Cell::new(FocusMode::PerFocus) };
}

/// Run `work` with the focus context forced to `mode`.
#[cfg(test)]
pub(crate) fn with_focus_mode<T>(mode: FocusMode, work: impl FnOnce() -> T) -> T {
    let previous = FOCUS_MODE.with(|m| m.replace(mode));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    FOCUS_MODE.with(|m| m.set(previous));
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The context one focus loads.
pub(super) struct FocusContext {
    /// Forward predicate ids; `None` loads every current fact of the focus.
    pub(super) forward: Option<Vec<i64>>,
    /// Incoming predicates whose edges are all loaded.
    pub(super) incoming: BTreeSet<String>,
    /// `sh:targetObjectsOf` predicates the focus matched but no matched shape
    /// reads inversely: one edge is enough for the validator to target it.
    pub(super) discovery: BTreeSet<String>,
}

impl Store {
    /// The context `entity` loads in `graph`. `global` is the global plan's
    /// forward narrowing, used whenever per-focus narrowing does not apply.
    pub(super) fn focus_context(
        &self,
        plan: &CardinalityPlan,
        global: Option<&[i64]>,
        entity: i64,
        graph: i64,
    ) -> Result<FocusContext> {
        let fallback = || FocusContext {
            forward: global.map(<[i64]>::to_vec),
            incoming: plan.incoming_predicates.clone(),
            discovery: BTreeSet::new(),
        };
        #[cfg(test)]
        match FOCUS_MODE.with(std::cell::Cell::get) {
            FocusMode::PerFocus => {}
            FocusMode::Global => return Ok(fallback()),
            FocusMode::Full => {
                return Ok(FocusContext {
                    forward: None,
                    incoming: plan.incoming_predicates.clone(),
                    discovery: BTreeSet::new(),
                });
            }
        }
        let focus_plan = &plan.focus_reach;
        if !focus_plan.bounded {
            return Ok(fallback());
        }
        let mut reach = focus_plan.shared.clone();
        let mut discovery = BTreeSet::new();
        if !focus_plan.by_class.is_empty() {
            let Some(classes) = self.focus_classes(entity, graph)? else {
                return Ok(fallback());
            };
            for class in &classes {
                if let Some(matched) = focus_plan.by_class.get(class) {
                    reach.merge(matched);
                }
            }
        }
        if !focus_plan.by_node.is_empty()
            && let Some(matched) = focus_plan.by_node.get(&self.resolve(entity)?)
        {
            reach.merge(matched);
        }
        for (predicate, matched) in &focus_plan.by_subjects_of {
            if self.has_edge(entity, predicate, graph, false)? {
                reach.merge(matched);
            }
        }
        for (predicate, matched) in &focus_plan.by_objects_of {
            if self.has_edge(entity, predicate, graph, true)? {
                reach.merge(matched);
                discovery.insert(predicate.clone());
            }
        }
        if !reach.bounded {
            return Ok(fallback());
        }
        self.bounded_focus_context(plan, &reach, &discovery)
    }

    fn bounded_focus_context(
        &self,
        plan: &CardinalityPlan,
        reach: &Reach,
        discovery: &BTreeSet<String>,
    ) -> Result<FocusContext> {
        let mut forward = Vec::new();
        for iri in reach.forward.iter().map(String::as_str).chain([RDF_TYPE]) {
            if let Some(id) = self.lookup(iri)? {
                forward.push(id);
            }
        }
        forward.sort_unstable();
        forward.dedup();
        // The global incoming set is what today's context loads for every
        // focus; keep only the part a matched shape reads, so narrowing never
        // ADDS context the global path would not have had.
        let incoming: BTreeSet<_> = reach
            .inverse
            .intersection(&plan.incoming_predicates)
            .cloned()
            .collect();
        let discovery = discovery.difference(&incoming).cloned().collect();
        Ok(FocusContext {
            forward: Some(forward),
            incoming,
            discovery,
        })
    }

    /// The focus's post-state types in every graph the context reads types
    /// from, closed over `rdfs:subClassOf`, as IRIs. Derived type context
    /// counts too. `None` when the hierarchy exceeds the node budget.
    fn focus_classes(&self, entity: i64, graph: i64) -> Result<Option<BTreeSet<String>>> {
        let mut graphs: BTreeSet<i64> = self.reference_type_graphs(graph).into_iter().collect();
        graphs.insert(graph);
        graphs.insert(crate::schema::ROOT_GRAPH);
        let mut pending = Vec::new();
        if let Some(rdf_type) = self.lookup(RDF_TYPE)? {
            pending.extend(self.current_refs(entity, rdf_type, &graphs)?);
        }
        if let Some(triples) = &self.derived_type_context {
            let subject = self.resolve(entity)?;
            for [s, p, o] in triples {
                if *s == subject && p == RDF_TYPE {
                    pending.push(self.intern(o)?);
                }
            }
        }
        let subclass = self.lookup(SUBCLASS_OF)?;
        let mut seen = BTreeSet::new();
        while let Some(class) = pending.pop() {
            if !seen.insert(class) {
                continue;
            }
            if seen.len() > CONTEXT_NODE_BUDGET {
                return Ok(None);
            }
            if let Some(subclass) = subclass {
                pending.extend(self.current_refs(class, subclass, &graphs)?);
            }
        }
        seen.into_iter()
            .map(|class| self.resolve(class))
            .collect::<Result<_>>()
            .map(Some)
    }

    /// Current entity values of `entity`'s `attribute` in any of `graphs`.
    fn current_refs(
        &self,
        entity: i64,
        attribute: i64,
        graphs: &BTreeSet<i64>,
    ) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT v FROM facts WHERE e=?1 AND a=?2 AND g=?3 \
             AND op=1 AND valid_to IS NULL",
        )?;
        for &g in graphs {
            let mut rows = stmt.query(rusqlite::params![entity, attribute, g])?;
            while let Some(row) = rows.next()? {
                if let crate::Value::Ref(value) =
                    crate::Value::from_bytes(&row.get::<_, Vec<u8>>(0)?)?
                {
                    out.push(value);
                }
            }
        }
        Ok(out)
    }

    /// Whether `entity` has a current `predicate` edge in `graph`, outgoing
    /// or (`incoming`) pointing at it.
    fn has_edge(&self, entity: i64, predicate: &str, graph: i64, incoming: bool) -> Result<bool> {
        let Some(attribute) = self.lookup(predicate)? else {
            return Ok(false);
        };
        let found: Option<i64> = if incoming {
            self.conn
                .prepare_cached(
                    "SELECT 1 FROM facts INDEXED BY idx_vaet WHERE v=?1 AND a=?2 \
                     AND g=?3 AND op=1 AND valid_to IS NULL LIMIT 1",
                )?
                .query_row(
                    rusqlite::params![crate::Value::Ref(entity).to_bytes(), attribute, graph],
                    |row| row.get(0),
                )
                .optional()?
        } else {
            self.conn
                .prepare_cached(
                    "SELECT 1 FROM facts WHERE e=?1 AND a=?2 AND g=?3 \
                     AND op=1 AND valid_to IS NULL LIMIT 1",
                )?
                .query_row(rusqlite::params![entity, attribute, graph], |row| {
                    row.get(0)
                })
                .optional()?
        };
        Ok(found.is_some())
    }

    /// One current incoming `predicate` edge per discovery predicate: enough
    /// for the validator to select `object` as a `sh:targetObjectsOf` focus
    /// without reading every edge of a node named by 10^5 subjects.
    pub(super) fn append_object_target_witnesses(
        &self,
        facts: &mut Vec<crate::Fact>,
        object: i64,
        graph: i64,
        predicates: &BTreeSet<String>,
    ) -> Result<()> {
        let bytes = crate::Value::Ref(object).to_bytes();
        for predicate in predicates {
            let Some(attribute) = self.lookup(predicate)? else {
                continue;
            };
            let mut stmt = self.conn.prepare_cached(
                "SELECT e,a,v,tx,valid_from,valid_to FROM facts INDEXED BY idx_vaet \
                 WHERE v=?1 AND a=?2 AND g=?3 AND op=1 AND valid_to IS NULL LIMIT 1",
            )?;
            let mut rows = stmt.query(rusqlite::params![bytes, attribute, graph])?;
            if let Some(row) = rows.next()? {
                if facts.len() >= super::shacl_poststate::CONTEXT_FACT_BUDGET as usize {
                    return Err(crate::Error::CannotVerify(
                        "post-state SHACL context exceeds 100000 facts".into(),
                    ));
                }
                facts.push(crate::Fact {
                    entity: row.get(0)?,
                    attribute: row.get(1)?,
                    value: crate::Value::from_bytes(&row.get::<_, Vec<u8>>(2)?)?,
                    tx: row.get(3)?,
                    valid_from: row.get(4)?,
                    valid_to: row.get(5)?,
                    op: crate::Op::Assert,
                });
            }
        }
        Ok(())
    }
}
