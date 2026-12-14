//! Exclusive phase timing, enabled only inside an episode's writer window.
use std::{cell::RefCell, marker::PhantomData, rc::Rc, time::Instant};

/// Fixed labels: payload values can never introduce a phase series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Phase {
    /// Remaining work within actual writer windows.
    Bookkeeping,
    /// Index loading, embedding/vector matching and revalidation.
    Resolution,
    /// Label matching, excusals and strict adjudication.
    NearDuplicate,
    /// Admission effects, retraction and post-state shape gates.
    ShaclValidation,
    /// Fact/source-claim mutations and their automatic SQL indexes.
    Insert,
    /// Lexical, label-cache and read-model maintenance.
    IndexMaintenance,
    /// Episode materialization, reconciliation and graph bookkeeping.
    ProvenanceAndGraph,
    /// Savepoint release/rollback and explicit outer commit.
    Commit,
    /// Staging and governance admission outside nested phases.
    Guards,
    /// Automatic embedding collection, in-lock inference and application.
    Embedding,
    /// Build candidate text and compare it with the existing vector's text.
    EmbeddingText,
    /// Rebuild current text and check graph ownership before vector writes.
    EmbeddingRecheck,
    /// Retire or persist vectors, including named-search bookkeeping.
    EmbeddingApply,
    /// Verify read-state evidence before reusing prepared admission.
    ShaclPreparationCheck,
    /// Pure payload evaluation when reader preparation is unavailable or stale.
    ShaclWriterPreflight,
}
impl Phase {
    pub(crate) const ALL: [Self; 15] = [
        Self::Bookkeeping,
        Self::Resolution,
        Self::NearDuplicate,
        Self::ShaclValidation,
        Self::Insert,
        Self::IndexMaintenance,
        Self::ProvenanceAndGraph,
        Self::Commit,
        Self::Guards,
        Self::Embedding,
        Self::EmbeddingText,
        Self::EmbeddingRecheck,
        Self::EmbeddingApply,
        Self::ShaclPreparationCheck,
        Self::ShaclWriterPreflight,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Bookkeeping => "bookkeeping",
            Self::Resolution => "resolution",
            Self::NearDuplicate => "near_duplicate",
            Self::ShaclValidation => "shacl_validation",
            Self::Insert => "insert",
            Self::IndexMaintenance => "index_maintenance",
            Self::ProvenanceAndGraph => "provenance_and_graph",
            Self::Commit => "commit",
            Self::Guards => "guards",
            Self::Embedding => "embedding",
            Self::EmbeddingText => "embedding_text",
            Self::EmbeddingRecheck => "embedding_recheck",
            Self::EmbeddingApply => "embedding_apply",
            Self::ShaclWriterPreflight => "shacl_writer_preflight",
            Self::ShaclPreparationCheck => "shacl_preparation_check",
        }
    }
}

struct State {
    phase: Phase,
    last: Instant,
    seconds: [f64; Phase::ALL.len()],
    depth: usize,
    windows: usize,
}
impl State {
    fn switch(&mut self, phase: Phase, now: Instant) -> Phase {
        self.seconds[self.phase as usize] += now.duration_since(self.last).as_secs_f64();
        self.last = now;
        std::mem::replace(&mut self.phase, phase)
    }
}
thread_local! { static CURRENT: RefCell<Option<State>> = const { RefCell::new(None) }; }

/// A lexical phase; nested phases pause their parent's clock rather than
/// double-counting. Inactive callers do not read the clock (including Wasm).
#[must_use]
pub struct Span {
    previous: Option<Phase>,
    _thread: PhantomData<Rc<()>>,
}
/// Start a phase only if the HTTP writer installed an observation.
pub fn phase(phase: Phase) -> Span {
    Span {
        previous: CURRENT.with(|c| {
            c.borrow_mut()
                .as_mut()
                .filter(|s| s.depth > 0)
                .map(|s| s.switch(phase, Instant::now()))
        }),
        _thread: PhantomData,
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some(previous) = self.previous {
            CURRENT.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut().filter(|s| s.depth > 0) {
                    s.switch(previous, Instant::now());
                }
            });
        }
    }
}

struct Scope {
    previous: Option<State>,
    client: String,
}
impl Drop for Scope {
    fn drop(&mut self) {
        let state = CURRENT.with(|c| c.replace(self.previous.take())).unwrap();
        if state.windows > 0 {
            crate::metrics::metrics().observe_episode_phases(&self.client, &state.seconds);
        }
    }
}

/// Call around the blocking episode continuation. The server's actual writer
/// guards enable timing, summing all windows into one sample per episode.
/// Every exit after an acquisition, including errors and unwinding, is recorded.
/// Reader preparation, lock wait and post-unlock inference are excluded.
pub fn observe_episode<T>(client: &str, work: impl FnOnce() -> T) -> T {
    let previous = CURRENT.with(|c| {
        c.replace(Some(State {
            phase: Phase::Bookkeeping,
            last: Instant::now(),
            seconds: [0.; Phase::ALL.len()],
            depth: 0,
            windows: 0,
        }))
    });
    let _scope = Scope {
        previous,
        client: crate::metrics::normalize_client(Some(client), None),
    };
    work()
}

/// Owned by the server's actual writer guard. Inactive outside an episode.
#[must_use]
pub struct WriterWindow {
    active: bool,
    _thread: PhantomData<Rc<()>>,
}
/// Call only after acquiring a writer; drop immediately before unlocking it.
pub fn writer_window() -> WriterWindow {
    let active = CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let Some(s) = c.as_mut() else {
            return false;
        };
        if s.depth == 0 {
            s.last = Instant::now();
            s.phase = Phase::Bookkeeping;
            s.windows += 1;
        }
        s.depth += 1;
        true
    });
    WriterWindow {
        active,
        _thread: PhantomData,
    }
}
impl Drop for WriterWindow {
    fn drop(&mut self) {
        if self.active {
            CURRENT.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    s.depth -= 1;
                    if s.depth == 0 {
                        s.switch(Phase::Bookkeeping, Instant::now());
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn nested_phases_partition_time_and_restore_parent() {
        let start = Instant::now();
        let mut s = State {
            phase: Phase::Resolution,
            last: start,
            seconds: [0.; Phase::ALL.len()],
            depth: 1,
            windows: 1,
        };
        let parent = s.switch(Phase::NearDuplicate, start + Duration::from_secs(2));
        s.switch(parent, start + Duration::from_secs(5));
        s.switch(Phase::Bookkeeping, start + Duration::from_secs(7));
        assert_eq!(s.seconds[Phase::Resolution as usize], 4.);
        assert_eq!(s.seconds[Phase::NearDuplicate as usize], 3.);
        assert_eq!(s.seconds.iter().sum::<f64>(), 7.);
    }
    #[test]
    fn inactive_spans_errors_and_unwinds_do_not_leak_context() {
        assert!(phase(Phase::Commit).previous.is_none());
        assert_eq!(
            observe_episode("profile-test", || {
                let _writer = writer_window();
                Err::<(), _>(7)
            }),
            Err(7)
        );
        let _ = std::panic::catch_unwind(|| {
            observe_episode("profile-test", || {
                let _writer = writer_window();
                let _phase = phase(Phase::Insert);
                panic!("fixture");
            })
        });
        assert!(CURRENT.with(|c| c.borrow().is_none()));
        observe_episode("profile-test", || {
            let _writer = writer_window();
            let _outer = phase(Phase::Resolution);
            observe_episode("nested-profile-test", || {
                let _writer = writer_window();
                let _inner = phase(Phase::Commit);
            });
            assert_eq!(
                CURRENT.with(|c| c.borrow().as_ref().unwrap().phase),
                Phase::Resolution
            );
        });
        assert!(CURRENT.with(|c| c.borrow().is_none()));
    }

    #[test]
    fn unlocked_intervals_do_not_advance_any_phase() {
        observe_episode("profile-windows", || {
            assert!(phase(Phase::Insert).previous.is_none());
            {
                let _writer = writer_window();
                let _insert = phase(Phase::Insert);
            }
            let first = CURRENT.with(|c| c.borrow().as_ref().unwrap().seconds);
            {
                let _inactive = phase(Phase::Resolution);
            }
            assert_eq!(
                CURRENT.with(|c| c.borrow().as_ref().unwrap().seconds),
                first
            );
            {
                let _writer = writer_window();
                let _embedding = phase(Phase::Embedding);
            }
            CURRENT.with(|c| {
                let c = c.borrow();
                let s = c.as_ref().unwrap();
                assert_eq!(s.windows, 2);
                assert_eq!(s.depth, 0);
                assert_eq!(s.seconds[Phase::Resolution as usize], 0.);
                assert!(s.seconds[Phase::Insert as usize] > 0.);
                assert!(s.seconds[Phase::Embedding as usize] > 0.);
            });
        });
    }
}
