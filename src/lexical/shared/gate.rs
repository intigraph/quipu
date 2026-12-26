//! Test control for the order of snapshot pins, attachments and commits.
//!
//! One eligible worker at a time holds a turn from before it pins its
//! snapshot until its attachment is decided. The boundary callback runs while
//! the turn is held, between workers or inside a version check. A turn
//! waits only for the current holder, never for a worker that might not exist.
use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Point {
    Between(usize),
    BeforePin(usize),
}

type Boundary = Box<dyn FnMut(Point) + Send>;

struct State {
    busy: bool,
    started: bool,
    eligible: usize,
    attached: usize,
    boundary: Boundary,
}

struct Gate {
    state: Mutex<State>,
    free: Condvar,
}

impl Gate {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static GATES: LazyLock<Mutex<HashMap<String, Arc<Gate>>>> = LazyLock::new(Default::default);

fn gates() -> MutexGuard<'static, HashMap<String, Arc<Gate>>> {
    GATES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Removes the gate for its store when dropped.
pub(crate) struct Installed {
    path: String,
    gate: Arc<Gate>,
}

/// Control eligible workers on the store at `path`.
pub(crate) fn install(path: &str, boundary: impl FnMut(Point) + Send + 'static) -> Installed {
    let gate = Arc::new(Gate {
        state: Mutex::new(State {
            busy: false,
            started: false,
            eligible: 0,
            attached: 0,
            boundary: Box::new(boundary),
        }),
        free: Condvar::new(),
    });
    let previous = gates().insert(path.to_owned(), gate.clone());
    assert!(previous.is_none(), "one gate per store");
    Installed {
        path: path.to_owned(),
        gate,
    }
}

impl Installed {
    /// Workers whose attachment was decided, and how many of them attached.
    pub(crate) fn counts(&self) -> [usize; 2] {
        let state = self.gate.state();
        [state.eligible, state.attached]
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        gates().remove(&self.path);
    }
}

pub(crate) struct Turn(Arc<Gate>);

/// Wait for the current holder, or return at once when no gate is installed.
pub(crate) fn turn(path: &str) -> Option<Turn> {
    let gate = gates().get(path)?.clone();
    let mut state = gate.state();
    while state.busy {
        state = gate
            .free
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    state.busy = true;
    if !state.started {
        state.started = true;
        (state.boundary)(Point::Between(0));
    }
    drop(state);
    Some(Turn(gate))
}

impl Turn {
    /// Commit here to invalidate just this worker's version check.
    pub(crate) fn before_pin(&self) {
        let mut state = self.0.state();
        let decided = state.eligible;
        (state.boundary)(Point::BeforePin(decided));
    }

    /// Record this worker's decision, then run the boundary that follows it.
    pub(crate) fn finish(self, attached: bool) {
        let mut state = self.0.state();
        state.eligible += 1;
        state.attached += usize::from(attached);
        let decided = state.eligible;
        (state.boundary)(Point::Between(decided));
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.state().busy = false;
        self.0.free.notify_one();
    }
}
