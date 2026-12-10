//! Incremental post-state CHECK with nested timing observations.

use std::collections::BTreeSet;

use super::{Datum, Store, context_budget_exhausted};
use crate::store::shacl_new_graph::{COMPONENTS, VALUE_SETS};
use crate::time::Stopwatch;
use crate::{Error, Result};

impl Store {
    pub(super) fn check_poststate_cardinality(
        &mut self,
        shapes: &str,
        datums: &[Datum],
        graph: i64,
        tx_id: i64,
    ) -> Result<()> {
        // The caller selects reject shapes using its existing admission policy.
        // CLI --shapes and inline episode shapes remain strict, as before.
        // Reuse batch's compiled schema and relative-IRI base. Inactive shapes
        // must not impose unsupported-path or context-gathering obligations.
        let planning = Stopwatch::start();
        let plan = crate::shacl::cached_validator(shapes)?.cardinality_plan()?;
        self.poststate_profile.plan += planning.elapsed();
        if plan.requires_atomic_graph && !datums.is_empty() {
            if self.graph_is_new(graph, tx_id)? {
                return self.check_new_graph_in_batch(shapes, graph);
            }
            return Err(Error::CannotVerify(
                "incremental SHACL targetWhere, node expressions or reifiers require a complete graph; \
                 submit one complete document to a fresh graph instead".into(),
            ));
        }
        if !(plan.has_value_set_constraint || plan.has_value_constraint) || datums.is_empty() {
            return Ok(());
        }
        let checking = Stopwatch::start();
        // Time the result before propagating it: refused/error paths are observations too.
        macro_rules! timed {
            ($field:ident, $work:expr) => {{
                let started = Stopwatch::start();
                let result = $work;
                self.poststate_profile.$field += started.elapsed();
                result
            }};
        }

        // A graph with no history before this write holds exactly what it
        // staged: judge it whole, in batch, rather than per focus under the
        // incremental context cap (aegis-t16).
        let is_new = timed!(check_graph, self.graph_is_new(graph, tx_id));
        let is_new = match is_new {
            Ok(is_new) => is_new,
            Err(error) => {
                self.poststate_profile.check += checking.elapsed();
                return Err(error);
            }
        };
        if is_new {
            let result = timed!(
                check_new_graph,
                self.check_new_graph_in_batch(shapes, graph)
            );
            self.poststate_profile.check += checking.elapsed();
            return result;
        }
        let result = (|| {
            let subjects: BTreeSet<_> = datums
                .iter()
                .flat_map(|d| {
                    // Object targets can become applicable when this write adds an
                    // incoming edge. Include referenced focuses without validating
                    // unrelated subjects elsewhere in the graph.
                    std::iter::once(d.entity).chain(match d.value {
                        crate::Value::Ref(object) => Some(object),
                        _ => None,
                    })
                })
                .collect();
            self.poststate_profile.check_subjects += subjects.len() as u64;
            let (mut value_focuses, mut owned) = timed!(
                check_ownership,
                (|| {
                    Ok::<_, Error>((
                        self.value_focuses(datums, &plan.object_target_predicates)?,
                        self.value_set_ownership(datums, graph, tx_id, &plan)?,
                    ))
                })()
            )?;
            let incoming_targets = plan.incoming_predicates.clone();
            // aegis-7aee: narrow each focus's stored context to what the loaded
            // shapes can read, when every reachable shape is boundable.
            let subject_attributes = self.bounded_subject_attributes(&plan)?;
            let mut facts = Vec::new();
            timed!(
                check_entities,
                (|| {
                    for &entity in &subjects {
                        // Only what the shapes selecting this focus read.
                        let focus = self.focus_context(
                            &plan,
                            subject_attributes.as_deref(),
                            entity,
                            graph,
                        )?;
                        timed!(
                            check_entity_bounded,
                            self.append_bounded_entity_in(
                                &mut facts,
                                entity,
                                graph,
                                focus.forward.as_deref(),
                            )
                        )?;
                        timed!(
                            check_entity_object_targets,
                            self.append_object_targets(
                                &mut facts,
                                &crate::Value::Ref(entity),
                                graph,
                                &focus.incoming,
                            )
                            .and_then(|()| self
                                .append_object_target_witnesses(
                                    &mut facts,
                                    entity,
                                    graph,
                                    &focus.discovery,
                                ))
                        )?;
                        timed!(
                            check_entity_reference_types,
                            (|| {
                                if graph != 0 && self.reference_type_graphs(graph).contains(&0) {
                                    // ROOT types can target focuses; ROOT values never affect cardinality.
                                    if let Some(rdf_type) = self
                                        .lookup("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")?
                                    {
                                        self.append_bounded_entity(
                                            &mut facts,
                                            entity,
                                            0,
                                            Some(rdf_type),
                                        )?;
                                    }
                                }
                                Ok::<_, Error>(())
                            })()
                        )?;
                    }
                    if !incoming_targets.is_empty() {
                        let mut seen = BTreeSet::new();
                        for datum in datums {
                            if !matches!(datum.value, crate::Value::Ref(_))
                                && seen.insert(datum.value.term_key())
                            {
                                if let oxrdf::Term::Literal(literal) =
                                    crate::rdf::value_to_term(self, &datum.value)?
                                {
                                    owned.whole.insert(literal.value().to_owned());
                                }
                                timed!(
                                    check_entity_object_targets,
                                    self.append_object_targets(
                                        &mut facts,
                                        &datum.value,
                                        graph,
                                        &incoming_targets,
                                    )
                                )?;
                            }
                        }
                    }
                    timed!(
                        check_entity_subclasses,
                        self.append_subclass_context(&mut facts, graph)
                    )?;
                    Ok::<_, Error>(())
                })()
            )?;
            // Preserve the pre-value-admission context. Exhausting this optional
            // repair budget falls back to the existing payload/maxCount path; a
            // partial context must never manufacture a new value violation.
            let base_len = facts.len();
            let value_context = timed!(
                check_values,
                (|| {
                    self.append_node_dependents(
                        &mut facts,
                        &mut value_focuses,
                        &subjects,
                        graph,
                        &plan.node_reference_predicates,
                    )?;
                    self.append_value_context(
                        &mut facts,
                        graph,
                        &plan.node_reference_predicates,
                        plan.has_class_constraint,
                    )?;
                    self.append_derived_type_context(&mut facts)?;
                    self.append_subclass_context(&mut facts, graph)
                })()
            );
            let complete_values = match value_context {
                Ok(()) => true,
                Err(Error::CannotVerify(message)) if context_budget_exhausted(&message) => {
                    facts.truncate(base_len);
                    self.observed_context_exhausted(&message);
                    self.poststate_profile.check_value_fallbacks += 1;
                    false
                }
                Err(error) => return Err(error),
            };
            self.poststate_profile.check_facts += facts.len() as u64;
            let data = timed!(check_encode, self.cardinality_context(&facts))?;
            self.observed_validator_input(shapes, &data, complete_values, false);
            let feedback = timed!(check_validate, crate::validate_shapes(shapes, &data));
            self.observed_validator_result(&feedback);
            let feedback = feedback?;
            let issues: Vec<_> = feedback
                .results
                .iter()
                .filter(|issue| {
                    let Some(component) = issue
                        .component
                        .trim_matches(['<', '>'])
                        .strip_prefix("http://www.w3.org/ns/shacl#")
                    else {
                        return false;
                    };
                    let focus = issue.focus_node.trim_matches(['<', '>']);
                    let mine = if VALUE_SETS.contains(&component) {
                        owned.owns(component, focus, issue.path.as_deref(), &plan)
                    } else {
                        complete_values
                            && COMPONENTS.contains(&component)
                            && value_focuses.contains(focus)
                    };
                    mine && issue.severity.eq_ignore_ascii_case("violation")
                })
                .collect();
            // Value debt the focus had before this transaction (aegis-g51c C12).
            let issues = timed!(
                check_debt,
                crate::shacl_debt::new_only(self, shapes, &data, issues, graph, tx_id)
            )?;
            if issues.is_empty() {
                return Ok(());
            }
            Err(Error::ValidationFailed {
                violations: issues.len(),
                messages: issues
                    .iter()
                    .map(|issue| {
                        format!(
                            "post-state {} on {}: {}",
                            issue.component,
                            issue.focus_node,
                            issue
                                .message
                                .as_deref()
                                .unwrap_or("post-state value constraint violated"),
                        )
                    })
                    .collect(),
            })
        })();
        self.poststate_profile.check += checking.elapsed();
        match result {
            Err(Error::CannotVerify(message))
                if !plan.has_value_set_constraint && context_budget_exhausted(&message) =>
            {
                self.observed_context_exhausted(&message);
                Ok(())
            }
            result => result,
        }
    }

    /// The predicate ids a bounded focus context loads: the plan's subject
    /// predicates plus `rdf:type` (class targets, `sh:class`, and the
    /// subclass walk all start from the focus's types). `None` means load the
    /// full focus context. A predicate the store has never interned has no
    /// facts to load and is skipped.
    fn bounded_subject_attributes(
        &self,
        plan: &crate::shacl::write_paths::CardinalityPlan,
    ) -> Result<Option<Vec<i64>>> {
        if !plan.subject_context_bounded {
            return Ok(None);
        }
        let mut ids = Vec::new();
        for iri in plan
            .subject_predicates
            .iter()
            .map(String::as_str)
            .chain(["http://www.w3.org/1999/02/22-rdf-syntax-ns#type"])
        {
            if let Some(id) = self.lookup(iri)? {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(Some(ids))
    }
}
