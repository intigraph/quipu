//! Per-focus reach of the loaded shapes for the post-state SHACL check.
//!
//! The global cardinality plan unions every predicate any shape reads and
//! loads that union for every focus. One shape it cannot bound (`sh:closed`,
//! SPARQL, ...) anywhere in the loaded set then makes EVERY focus load its
//! full current facts. A repository node named by every GitHub delivery
//! carries one provenance fact per delivery, so its full context grows with
//! the store until writes hit the context budget and are refused.
//!
//! This plan instead records, per target, what the shapes selected by that
//! target read from their focus: forward predicates, inverse predicates, and
//! whether that reach is boundable at all. At write time a focus loads only
//! the reach of the shapes whose targets it matches ([`FocusReachPlan`]), plus
//! the reach of every shape that can be applied to a node as a VALUE
//! (`sh:node`, logical and qualified components of a property shape), which
//! is loaded for every focus because any focus can be some other node's value.
//!
//! Fail closed: an unknown or dynamic target makes the whole plan unbounded
//! (every focus loads as before), and an unboundable component makes the
//! reach of the shapes containing it unbounded (those focuses load in full).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rudof_rdf::rdf_core::term::literal::Literal as _;
use rudof_rdf::rdf_core::{Rdf, SHACLPath};
use rudof_rdf::rdf_impl::OxigraphInMemory;
use shacl_engine::ir::{IRComponent, IRSchema, ShapeLabelIdx};
use shacl_engine::types::Target;

/// What a set of shapes reads from the node they are applied to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reach {
    /// Predicates read from the focus's own facts.
    pub(crate) forward: BTreeSet<String>,
    /// Predicates read from facts pointing AT the focus.
    pub(crate) inverse: BTreeSet<String>,
    /// False when some shape reads more than named predicates (`sh:closed`,
    /// SPARQL, `sh:subsetOf`, expressions): the focus needs its full context.
    pub(crate) bounded: bool,
}

impl Default for Reach {
    fn default() -> Self {
        Self {
            forward: BTreeSet::new(),
            inverse: BTreeSet::new(),
            bounded: true,
        }
    }
}

impl Reach {
    pub(crate) fn merge(&mut self, other: &Reach) {
        self.forward.extend(other.forward.iter().cloned());
        self.inverse.extend(other.inverse.iter().cloned());
        self.bounded &= other.bounded;
    }
}

/// Reach per target kind and key, and the value-level reach shared by all.
#[derive(Clone, Debug)]
pub(crate) struct FocusReachPlan {
    /// False when some target cannot be matched statically (`sh:targetWhere`,
    /// a dynamic `sh:targetNode`, a malformed target): no per-focus
    /// narrowing, every focus loads exactly as the global plan says.
    pub(crate) bounded: bool,
    /// `sh:targetClass` and implicit class targets, by class IRI. A focus
    /// matches through any of its types or their superclasses.
    pub(crate) by_class: BTreeMap<String, Reach>,
    pub(crate) by_node: BTreeMap<String, Reach>,
    pub(crate) by_subjects_of: BTreeMap<String, Reach>,
    pub(crate) by_objects_of: BTreeMap<String, Reach>,
    /// Shapes applied to value nodes, and the later steps of complex paths.
    pub(crate) shared: Reach,
}

fn iri_of(object: &rudof_rdf::rdf_core::term::Object) -> Option<String> {
    let term = OxigraphInMemory::object_as_term(object).to_string();
    term.strip_prefix('<')
        .and_then(|t| t.strip_suffix('>'))
        .map(str::to_owned)
}

fn constant_true(expr: Option<&shacl_engine::ir::IRNodeExpr>) -> bool {
    expr.and_then(shacl_engine::ir::IRNodeExpr::as_constant)
        .map(|value| OxigraphInMemory::object_as_term(&value))
        .and_then(|term| OxigraphInMemory::term_as_literal(&term).ok())
        .and_then(|literal| literal.to_bool())
        .unwrap_or(false)
}

/// Every predicate step of `path`, forward or inverse (an inverse path flips
/// the direction of every step inside it).
fn path_steps(path: &SHACLPath, inverted: bool, out: &mut Reach) {
    match path {
        SHACLPath::Predicate { pred } => {
            let set = if inverted {
                &mut out.inverse
            } else {
                &mut out.forward
            };
            set.insert(pred.as_str().to_owned());
        }
        SHACLPath::Inverse { path } => path_steps(path, !inverted, out),
        SHACLPath::Alternative { paths } | SHACLPath::Sequence { paths } => {
            for member in paths {
                path_steps(member, inverted, out);
            }
        }
        SHACLPath::ZeroOrMore { path }
        | SHACLPath::OneOrMore { path }
        | SHACLPath::ZeroOrOne { path } => path_steps(path, inverted, out),
    }
}

/// A path is one hop when every member reads the focus's own edges only.
fn one_hop(path: &SHACLPath) -> bool {
    match path {
        SHACLPath::Predicate { .. } => true,
        SHACLPath::Inverse { path } => matches!(path.as_ref(), SHACLPath::Predicate { .. }),
        SHACLPath::Alternative { paths } => paths.iter().all(one_hop),
        _ => false,
    }
}

/// Record `path` against the focus. A multi-hop path also reads the
/// intermediate nodes' edges; those nodes may be other focuses of the same
/// write, so every step goes into the shared reach as well (over-approximate).
fn plan_path(path: &SHACLPath, focus: &mut Reach, shared: &mut Reach) {
    path_steps(path, false, focus);
    if !one_hop(path) {
        path_steps(path, false, shared);
    }
}

struct Walker<'a> {
    schema: &'a IRSchema,
    /// Shapes applied to value nodes, not yet folded into the shared reach.
    values: Vec<ShapeLabelIdx>,
    shared: Reach,
}

impl Walker<'_> {
    /// The reach of `start` applied to one focus: its own path, components,
    /// property shapes and node-level logical components. Shapes applied to
    /// that focus's values are queued in `self.values`.
    fn walk(&mut self, start: ShapeLabelIdx) -> Reach {
        let mut reach = Reach::default();
        let mut stack = vec![start];
        let mut seen = HashSet::new();
        while let Some(index) = stack.pop() {
            if !seen.insert(index) {
                continue;
            }
            let Some(shape) = self.schema.get_shape_from_idx(&index) else {
                reach.bounded = false;
                continue;
            };
            if constant_true(shape.deactivated()) {
                continue;
            }
            if shape.reifier_info().is_some()
                || shape
                    .deactivated()
                    .is_some_and(|e| e.as_constant().is_none())
            {
                reach.bounded = false;
            }
            let is_property = shape.path().is_some();
            if let Some(path) = shape.path() {
                plan_path(path, &mut reach, &mut self.shared);
            }
            // A property shape's own property shapes and shape-valued
            // components apply to its value nodes; a node shape's apply to
            // the same focus.
            let mut nested = |targets: &[ShapeLabelIdx], stack: &mut Vec<ShapeLabelIdx>| {
                if is_property {
                    self.values.extend_from_slice(targets);
                } else {
                    stack.extend_from_slice(targets);
                }
            };
            nested(shape.property_shapes(), &mut stack);
            for component in shape.components() {
                match component {
                    IRComponent::Class(_)
                    | IRComponent::Datatype(_)
                    | IRComponent::NodeKind(_)
                    | IRComponent::MinCount(_)
                    | IRComponent::MaxCount(_)
                    | IRComponent::MinExclusive(_)
                    | IRComponent::MaxExclusive(_)
                    | IRComponent::MinInclusive(_)
                    | IRComponent::MaxInclusive(_)
                    | IRComponent::MinLength(_)
                    | IRComponent::MaxLength(_)
                    | IRComponent::Pattern(_)
                    | IRComponent::UniqueLang(_)
                    | IRComponent::LanguageIn(_)
                    | IRComponent::HasValue(_)
                    | IRComponent::In(_)
                    | IRComponent::Deactivated(_) => {}
                    IRComponent::Equals(other) => {
                        reach.forward.insert(other.iri().as_str().to_owned());
                    }
                    IRComponent::Disjoint(other) => {
                        reach.forward.insert(other.iri().as_str().to_owned());
                    }
                    IRComponent::LessThan(other) => {
                        reach.forward.insert(other.iri().as_str().to_owned());
                    }
                    IRComponent::LessThanOrEquals(other) => {
                        reach.forward.insert(other.iri().as_str().to_owned());
                    }
                    IRComponent::Closed(closed) => {
                        if closed.is_closed() {
                            reach.bounded = false;
                        }
                    }
                    IRComponent::SubsetOf(_)
                    | IRComponent::Expression(_)
                    | IRComponent::NodeByExpression(_)
                    | IRComponent::BasicSparql(_) => reach.bounded = false,
                    IRComponent::And(value) => nested(value.shapes(), &mut stack),
                    IRComponent::Or(value) => nested(value.shapes(), &mut stack),
                    IRComponent::Xone(value) => nested(value.shapes(), &mut stack),
                    IRComponent::Node(value) => nested(&[*value.shape()], &mut stack),
                    IRComponent::Not(value) => nested(&[*value.shape()], &mut stack),
                    IRComponent::QualifiedValueShape(value) => {
                        nested(&[*value.shape()], &mut stack);
                        nested(value.siblings(), &mut stack);
                    }
                }
            }
        }
        reach
    }
}

/// Build the per-focus reach plan for `schema`.
pub(crate) fn focus_reach_plan(schema: &IRSchema) -> FocusReachPlan {
    let mut plan = FocusReachPlan {
        bounded: true,
        by_class: BTreeMap::new(),
        by_node: BTreeMap::new(),
        by_subjects_of: BTreeMap::new(),
        by_objects_of: BTreeMap::new(),
        shared: Reach::default(),
    };
    let mut walker = Walker {
        schema,
        values: Vec::new(),
        shared: Reach::default(),
    };
    let roots: Vec<_> = schema
        .iter_with_targets()
        .filter_map(|(label, _)| schema.get_idx(label).copied())
        .collect();
    for root in roots {
        let Some(shape) = schema.get_shape_from_idx(&root) else {
            plan.bounded = false;
            continue;
        };
        if constant_true(shape.deactivated()) {
            continue;
        }
        let targets = shape.targets().clone();
        let reach = walker.walk(root);
        for target in &targets {
            let (map, key) = match target {
                Target::Class(class) | Target::ImplicitClass(class) => {
                    (&mut plan.by_class, iri_of(class))
                }
                Target::Node(node) => (
                    &mut plan.by_node,
                    node.as_constant().and_then(|value| iri_of(&value)),
                ),
                Target::SubjectsOf(pred) => {
                    (&mut plan.by_subjects_of, Some(pred.as_str().to_owned()))
                }
                Target::ObjectsOf(pred) => {
                    (&mut plan.by_objects_of, Some(pred.as_str().to_owned()))
                }
                _ => (&mut plan.by_node, None),
            };
            let Some(key) = key else {
                plan.bounded = false;
                continue;
            };
            let entry = map.entry(key.clone()).or_default();
            entry.merge(&reach);
            // The validator finds a sh:targetSubjectsOf focus by this edge.
            if matches!(target, Target::SubjectsOf(_)) {
                entry.forward.insert(key);
            }
        }
    }
    let mut seen = HashSet::new();
    while let Some(index) = walker.values.pop() {
        if seen.insert(index) {
            let reach = walker.walk(index);
            walker.shared.merge(&reach);
        }
    }
    plan.shared = walker.shared;
    plan
}

#[cfg(test)]
#[path = "shacl_focus_reach_tests.rs"]
mod tests;
