//! Carry the active dataset and budget through scalar expression helpers.
use super::{Bindings, Error, Expression, Result, Store, TemporalContext, Value};
use spargebra::algebra::GraphPattern;
use std::cell::OnceCell;

/// Scalar helpers use None for recoverable SPARQL errors. Keep a pattern
/// failure separate so even COALESCE cannot consume it. Each invocation
/// owns its error slot, including nested expressions in the inner pattern.
pub(in crate::sparql) struct Evaluation<'a> {
    store: &'a Store,
    ctx: &'a TemporalContext,
    error: OnceCell<Error>,
}

impl std::ops::Deref for Evaluation<'_> {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.store
    }
}

impl<'a> Evaluation<'a> {
    pub(in crate::sparql) fn run<T>(
        store: &'a Store,
        ctx: &'a TemporalContext,
        f: impl FnOnce(&Self) -> T,
    ) -> Result<T> {
        let eval = Self {
            store,
            ctx,
            error: OnceCell::new(),
        };
        let value = f(&eval);
        match eval.error.into_inner() {
            Some(err) => Err(err),
            None => Ok(value),
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.error.get().is_some()
    }

    pub(super) fn capture<T>(&self, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(err) => {
                let _ = self.error.set(err);
                None
            }
        }
    }

    pub(super) fn exists(&self, inner: &GraphPattern, row: &Bindings) -> Result<bool> {
        // Seed before scanning so a bound subject constrains the lookup.
        let (rows, _) =
            crate::sparql::pattern::eval_pattern_seeded(self.store, inner, self.ctx, row)?;
        Ok(!rows.is_empty())
    }
}

/// Evaluate an expression with the active dataset, deadline and row budgets.
/// Only recoverable SPARQL expression errors produce `Ok(None)`.
pub fn evaluate(
    store: &Store,
    expr: &Expression,
    row: &Bindings,
    ctx: &TemporalContext,
) -> Result<Option<Value>> {
    Evaluation::run(store, ctx, |eval| super::eval_value(eval, expr, row))
}
