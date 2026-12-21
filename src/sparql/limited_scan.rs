//! Prefix eligibility for lazy canonical triple deduplication.
use std::cell::Cell;

use spargebra::{
    algebra::{Expression, GraphPattern},
    term::{NamedNodePattern, TermPattern},
};

use super::{Bindings, TemporalContext};

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Grouped,
    GroupedRight,
    Unordered,
    Subject,
}

thread_local! {
    static ACTIVE: Cell<Order> = const { Cell::new(Order::Grouped) };
    #[cfg(test)]
    static ENTRIES: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_entries() -> usize {
    ENTRIES.with(|entries| entries.replace(0))
}

pub(super) fn active() -> bool {
    matches!(ACTIVE.get(), Order::Unordered | Order::Subject)
}

fn single_independent_leaf(pattern: &GraphPattern) -> bool {
    match pattern {
        GraphPattern::Project { inner, .. } | GraphPattern::Reduced { inner } => {
            single_independent_leaf(inner)
        }
        GraphPattern::Bgp { patterns } if patterns.len() == 1 => {
            let tp = &patterns[0];
            match (&tp.subject, &tp.predicate, &tp.object) {
                (
                    TermPattern::Variable(s),
                    NamedNodePattern::Variable(p),
                    TermPattern::Variable(o),
                ) => s != p && s != o && p != o,
                // A fixed predicate adds no variable equality constraint. Keep both
                // endpoints independent variables: in particular a variable
                // rdf:type object does not enter the subclass expansion path.
                (
                    TermPattern::Variable(s),
                    NamedNodePattern::NamedNode(_),
                    TermPattern::Variable(o),
                ) => s != o,
                _ => false,
            }
        }
        _ => false,
    }
}

pub(super) fn subject_order() -> bool {
    ACTIVE.with(Cell::get) == Order::Subject
}

pub(super) fn current(ctx: &TemporalContext, seed: &Bindings) -> bool {
    seed.is_empty()
        && ctx.valid_at.is_none()
        && ctx.as_of_tx.is_none()
        && !ctx.entails_rdfs
        && ctx.string_narrows.is_none()
}

/// Only an existence marker, not an arbitrary named-graph result prefix.
/// The constant projection cannot reject or multiply a leaf solution. Keep the
/// exact wrapper shape: no volatile expressions, filters, joins or graph vars.
pub(super) fn named_presence(
    pattern: &GraphPattern,
    ctx: &TemporalContext,
    seed: &Bindings,
) -> bool {
    if !current(ctx, seed) {
        return false;
    }
    let GraphPattern::Project { inner, variables } = pattern else {
        return false;
    };
    let GraphPattern::Extend {
        inner,
        variable,
        expression: Expression::Literal(_),
    } = inner.as_ref()
    else {
        return false;
    };
    if variables.as_slice() != [variable.clone()] {
        return false;
    }
    let GraphPattern::Graph {
        name: NamedNodePattern::NamedNode(_),
        inner,
    } = inner.as_ref()
    else {
        return false;
    };
    let GraphPattern::Bgp { patterns } = inner.as_ref() else {
        return false;
    };
    let [triple] = patterns.as_slice() else {
        return false;
    };
    let (TermPattern::Variable(subject), TermPattern::Variable(object)) =
        (&triple.subject, &triple.object)
    else {
        return false;
    };
    if subject == object || variable == subject || variable == object {
        return false;
    }
    match &triple.predicate {
        NamedNodePattern::Variable(predicate) => {
            predicate != subject && predicate != object && predicate != variable
        }
        // Type leaves have a separate subclass evaluator; retain its path.
        NamedNodePattern::NamedNode(predicate) => predicate.as_str() != crate::namespace::RDF_TYPE,
    }
}

/// A constant GRAPH only changes the leaf's scope. Keep the existing
/// type-expansion path and reject graph variables and nested operators.
pub(super) fn named_leaf(pattern: &GraphPattern) -> bool {
    let GraphPattern::Project { inner, .. } = pattern else {
        return false;
    };
    let GraphPattern::Graph {
        name: NamedNodePattern::NamedNode(_),
        inner,
    } = inner.as_ref()
    else {
        return false;
    };
    let GraphPattern::Bgp { patterns } = inner.as_ref() else {
        return false;
    };
    single_independent_leaf(inner)
        && !matches!(&patterns[0].predicate, NamedNodePattern::NamedNode(p) if p.as_str() == crate::namespace::RDF_TYPE)
}

pub(super) fn eligible(pattern: &GraphPattern, ctx: &TemporalContext, seed: &Bindings) -> bool {
    current(ctx, seed)
        && (single_independent_leaf(pattern)
            || named_leaf(pattern)
            || named_presence(pattern, ctx, seed))
}

/// Evaluation is synchronous. Restore nested scopes on both errors and unwind.
pub(super) fn scoped<T>(enabled: bool, evaluate: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    if enabled {
        ENTRIES.with(|entries| entries.set(entries.get() + 1));
    }
    with_order(
        if enabled {
            Order::Unordered
        } else {
            Order::Grouped
        },
        evaluate,
    )
}

pub(super) fn by_subject<T>(evaluate: impl FnOnce() -> T) -> T {
    with_order(Order::Subject, evaluate)
}

fn with_order<T>(order: Order, evaluate: impl FnOnce() -> T) -> T {
    struct Reset(Order);
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.with(|value| value.set(self.0));
        }
    }
    let _reset = Reset(ACTIVE.with(|value| value.replace(order)));
    evaluate()
}

pub(super) fn grouped_right() -> bool {
    ACTIVE.get() == Order::GroupedRight
}

pub(super) fn with_grouped_right<T>(evaluate: impl FnOnce() -> T) -> T {
    with_order(Order::GroupedRight, evaluate)
}
