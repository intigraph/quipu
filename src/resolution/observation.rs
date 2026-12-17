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
    Candidates,
    Rank,
    Serialize,
}

type Observer = Box<dyn Fn(Event)>;
thread_local! {
    static CURRENT: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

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
