//! Optional synchronous observer scoped to one resolution probe on a pooled thread.
use super::cache_counters::Lookup;
use std::cell::RefCell;

#[derive(Clone, Copy)]
pub enum Event {
    Labels,
    Lookup(Lookup),
    Input,
    Embed,
    Vector,
    Sparql,
    VectorCount,
    Candidates,
    Rank,
    Serialize,
}

type Observer = Box<dyn Fn(Event)>;
thread_local! {
    static CURRENT: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

/// Events are synchronous and thread-local. Keep label loading and cache
/// lookups on this thread or explicitly install an observer on each worker.
/// Nested scopes restore the caller's observer when they return.
pub fn scoped<T>(observe: impl Fn(Event) + 'static, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Observer>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0.take());
        }
    }
    let _restore = Restore(CURRENT.replace(Some(Box::new(observe))));
    run()
}

pub(crate) fn record(event: Event) {
    CURRENT.with_borrow(|observer| {
        if let Some(observer) = observer {
            observer(event);
        }
    });
}

#[cfg(test)]
#[test]
fn resolve_profile_observer_stays_on_the_installing_thread() {
    use std::{cell::Cell, rc::Rc};
    let seen = Rc::new(Cell::new(0));
    let count = seen.clone();
    scoped(
        move |_| count.set(count.get() + 1),
        || {
            record(Event::Labels);
            std::thread::spawn(|| record(Event::Lookup(Lookup::Hit)))
                .join()
                .unwrap();
            scoped(|_| {}, || record(Event::Labels));
            record(Event::Lookup(Lookup::Hit));
        },
    );
    record(Event::Labels);
    assert_eq!(seen.get(), 2);
}
