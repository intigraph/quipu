//! Synchronous v2-only evaluation scope. Legacy execution is never selected here.
use super::*;
use std::cell::Cell;

thread_local! {
    // None = legacy; Some(None) = strict; Some(Some(reason)) = whole refusal.
    static STATE: Cell<Option<Option<&'static str>>> = const { Cell::new(None) };
}

struct Scope(Option<Option<&'static str>>);
impl Drop for Scope {
    fn drop(&mut self) {
        let failure = STATE.with(|s| s.replace(self.0)).flatten();
        if self.0.is_some()
            && let Some(reason) = failure
        {
            reject(reason);
        }
    }
}

pub(crate) fn active() -> bool {
    STATE.with(|s| s.get().is_some())
}

/// Preserve query-only references without changing the legacy operation.
pub(crate) fn reference(
    store: &Store,
    iri: &str,
    legacy: impl FnOnce() -> Option<Value>,
) -> Option<Value> {
    if !active() {
        return legacy();
    }
    match store.lookup_all(iri).and_then(|ids| {
        ids.first()
            .copied()
            .map_or_else(|| store.query_ref(iri), Ok)
    }) {
        Ok(id) => Some(Value::Ref(id)),
        Err(_) => {
            reject("unresolved-ref");
            None
        }
    }
}

/// Mark an otherwise swallowed conversion failure. True only inside v2.
pub(crate) fn reject(reason: &'static str) -> bool {
    STATE.with(|state| match state.get() {
        None => false,
        Some(previous) => {
            state.set(Some(Some(previous.unwrap_or(reason))));
            true
        }
    })
}

/// Evaluate synchronously with strict term handling, restoring the previous
/// mode on success, error or unwind. A marked conversion failure refuses the
/// whole result even when ordinary SPARQL expression semantics swallow errors.
pub fn evaluate<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    let scope = Scope(STATE.with(|s| s.replace(Some(None))));
    let result = run();
    let failure = STATE.with(Cell::get).flatten();
    drop(scope);
    match failure {
        Some(reason) => Err(refusal(reason)),
        None => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_nested_thread_local_and_unwind_safe() {
        assert!(!active());
        assert!(!reject("bytes"));
        let failed = evaluate(|| {
            assert!(active());
            std::thread::spawn(|| assert!(!active())).join().unwrap();
            let _ = evaluate(|| {
                reject("bytes");
                Ok(())
            });
            Ok(())
        });
        assert!(failed.unwrap_err().to_string().contains("bytes"));
        assert!(!active());
        assert!(std::panic::catch_unwind(|| evaluate::<()>(|| panic!("control"))).is_err());
        assert!(!active());
    }
}
