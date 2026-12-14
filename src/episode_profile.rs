//! Exclusive HTTP episode timing with thread-local nested writer phases.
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
    /// Request middleware and JSON extraction.
    RequestRead,
    /// Read and write admission through blocking dispatch.
    AdmissionWait,
    /// Pooled reader acquisition, sync and preparation.
    ReaderPreparation,
    /// Waiting for the writer, including reacquisitions.
    WriterLockWait,
    /// Unlocked deferred embedding work.
    DeferredEmbedding,
    /// Response construction and return through middleware.
    Response,
}
impl Phase {
    pub(crate) const ALL: [Self; 21] = [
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
        Self::RequestRead,
        Self::AdmissionWait,
        Self::ReaderPreparation,
        Self::WriterLockWait,
        Self::DeferredEmbedding,
        Self::Response,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Response => "response",
            Self::DeferredEmbedding => "deferred_embedding",
            Self::WriterLockWait => "writer_lock_wait",
            Self::ReaderPreparation => "reader_preparation",
            Self::AdmissionWait => "admission_wait",
            Self::RequestRead => "request_read",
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

struct Clock {
    phase: Phase,
    last: Instant,
    seconds: [f64; Phase::ALL.len()],
}
impl Clock {
    fn new(phase: Phase, last: Instant) -> Self {
        Self {
            phase,
            last,
            seconds: [0.; Phase::ALL.len()],
        }
    }

    fn switch(&mut self, phase: Phase, now: Instant) -> Phase {
        self.seconds[self.phase as usize] += now.duration_since(self.last).as_secs_f64();
        self.last = now;
        std::mem::replace(&mut self.phase, phase)
    }
}
/// Shared only across HTTP and blocking boundaries. Nested writer spans
/// accumulate locally so they never take the request mutex.
#[derive(Clone)]
pub struct Request(std::sync::Arc<std::sync::Mutex<Clock>>);

impl Request {
    /// Start at the HTTP duration timer's origin.
    pub fn new(started: Instant) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(Clock::new(
            Phase::RequestRead,
            started,
        ))))
    }

    fn clock(&self) -> std::sync::MutexGuard<'_, Clock> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start the next exclusive interval.
    pub fn enter(&self, phase: Phase) -> Phase {
        self.clock().switch(phase, Instant::now())
    }

    /// Snapshot once at HTTP completion. Detached work cannot emit again.
    pub fn finish(
        self,
        metrics: &crate::metrics::Metrics,
        client: &str,
        started: Instant,
    ) -> std::time::Duration {
        let mut clock = self.clock();
        let now = Instant::now();
        clock.switch(Phase::Response, now);
        let seconds = clock.seconds;
        drop(clock);
        metrics.observe_episode_phases(client, &seconds);
        now.duration_since(started)
    }

    /// Install the writer profiler on the blocking thread.
    pub fn writer<T>(&self, work: impl FnOnce() -> T) -> T {
        self.enter(Phase::Response);
        observe(None, Some(self.clone()), work)
    }
}

struct State {
    clock: Clock,
    depth: usize,
    windows: usize,
    request: Option<Request>,
    resume: Phase,
}

/// Call immediately before a blocking writer acquisition.
pub fn waiting_for_writer() {
    CURRENT.with(|c| {
        if let Some(s) = c.borrow_mut().as_mut()
            && let Some(request) = &s.request
        {
            s.resume = request.enter(Phase::WriterLockWait);
        }
    });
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
                .map(|s| s.clock.switch(phase, Instant::now()))
        }),
        _thread: PhantomData,
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some(previous) = self.previous {
            CURRENT.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut().filter(|s| s.depth > 0) {
                    s.clock.switch(previous, Instant::now());
                }
            });
        }
    }
}

struct Scope {
    previous: Option<State>,
    client: Option<String>,
}
impl Drop for Scope {
    fn drop(&mut self) {
        let state = CURRENT.with(|c| c.replace(self.previous.take())).unwrap();
        if state.windows > 0
            && let Some(client) = &self.client
        {
            crate::metrics::metrics().observe_episode_phases(client, &state.clock.seconds);
        }
    }
}

/// Call around the blocking episode continuation. The server's actual writer
/// guards enable timing, summing all windows into one sample per episode.
/// Every exit after an acquisition, including errors and unwinding, is recorded.
/// Reader preparation, lock wait and post-unlock inference are excluded.
pub fn observe_episode<T>(client: &str, work: impl FnOnce() -> T) -> T {
    observe(
        Some(crate::metrics::normalize_client(Some(client), None)),
        None,
        work,
    )
}

fn observe<T>(client: Option<String>, request: Option<Request>, work: impl FnOnce() -> T) -> T {
    let previous = CURRENT.with(|c| {
        c.replace(Some(State {
            clock: Clock::new(Phase::Bookkeeping, Instant::now()),
            request,
            resume: Phase::Response,
            depth: 0,
            windows: 0,
        }))
    });
    let _scope = Scope { previous, client };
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
            let now = Instant::now();
            if let Some(request) = &s.request {
                request.clock().switch(Phase::Bookkeeping, now);
            }
            s.clock.last = now;
            s.clock.phase = Phase::Bookkeeping;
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
                        let now = Instant::now();
                        s.clock.switch(Phase::Bookkeeping, now);
                        if let Some(request) = &s.request {
                            // Replace the running bookkeeping interval with its
                            // exclusive breakdown. Until unlock a cancellation
                            // sees just the partial hold as bookkeeping.
                            let mut outer = request.clock();
                            outer.last = now;
                            outer.phase = s.resume;
                            for (total, local) in outer.seconds.iter_mut().zip(&mut s.clock.seconds)
                            {
                                *total += std::mem::take(local);
                            }
                        }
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
        let mut s = Clock::new(Phase::Resolution, start);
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
                CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.phase),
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
            let first = CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.seconds);
            {
                let _inactive = phase(Phase::Resolution);
            }
            assert_eq!(
                CURRENT.with(|c| c.borrow().as_ref().unwrap().clock.seconds),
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
                assert_eq!(s.clock.seconds[Phase::Resolution as usize], 0.);
                assert!(s.clock.seconds[Phase::Insert as usize] > 0.);
                assert!(s.clock.seconds[Phase::Embedding as usize] > 0.);
            });
        });
    }
}
