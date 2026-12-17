//! Per-request allocation accounting.
//!
//! A process recycled at 11 GB anonymous memory, built in under 30 s, and the
//! request log could not say which in-flight request allocated it. This module
//! attributes heap allocation to requests and names the in-flight requests when
//! resident memory crosses a threshold.
//!
//! ## How it measures
//!
//! Request store work runs on a fresh deep-stack thread per request (see
//! `blocking_pretracked`). A [`Span`] opened there reads jemalloc's own
//! per-thread counters: `thread.allocatedp` / `thread.deallocatedp` (pointers
//! to the counters jemalloc already maintains for every thread) and
//! `thread.peak` (the high-water of allocated minus deallocated since a reset).
//! The span costs a handful of `mallctl` calls at start and end; the
//! allocation fast path is untouched. A tracking global allocator scoped by a
//! task-local would instead add a thread-local lookup to every allocation in
//! the process, request or not, and would duplicate counters jemalloc keeps
//! anyway.
//!
//! The figures are scoped to the worker thread. Allocation a request causes on
//! another thread (a parallel search helper, the async reactor serializing the
//! response) is not attributed to it.
//!
//! ## Reading another thread's counters
//!
//! The RSS snapshot reports allocation so far for requests still running, so it
//! reads a worker's counters from the watcher thread through the pointers the
//! worker published. The pointers live in the worker's jemalloc thread state and
//! are valid while that thread lives. A span publishes them on its own thread
//! and withdraws them in `Drop` on that same thread, under the slot's lock, so
//! the watcher only dereferences a pointer whose thread has not yet left the
//! span. [`Span`] is `!Send` so it cannot be moved off the thread that opened it.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// At most one snapshot burst per this interval.
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(10);
/// How often the watcher samples resident memory.
const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// Heap allocation by one span, or by every finished span of a request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// Bytes allocated, whether or not later freed.
    pub(crate) alloc_bytes_total: u64,
    /// High-water of bytes allocated and not yet freed, relative to the start.
    pub(crate) peak_alloc_bytes: u64,
}

impl Usage {
    fn fold(self, other: Self) -> Self {
        Self {
            alloc_bytes_total: self
                .alloc_bytes_total
                .saturating_add(other.alloc_bytes_total),
            peak_alloc_bytes: self.peak_alloc_bytes.max(other.peak_alloc_bytes),
        }
    }
}

#[cfg(all(feature = "jemalloc", not(target_env = "msvc")))]
#[allow(unsafe_code)]
mod counters {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Pointers to one thread's jemalloc allocation counters.
    #[derive(Clone, Copy)]
    pub(super) struct Thread {
        allocated: *mut u64,
        deallocated: *mut u64,
    }

    // SAFETY: the pointers are only dereferenced while the owning thread is
    // inside the span that published them; see the module documentation.
    unsafe impl Send for Thread {}

    fn ctl<T>(name: &[u8], mut value: T) -> Option<T> {
        debug_assert_eq!(name.last(), Some(&0));
        let mut len = size_of::<T>();
        // SAFETY: `name` is NUL-terminated and `value`/`len` describe a buffer
        // of exactly the type jemalloc documents for each name used here.
        let rc = unsafe {
            tikv_jemalloc_sys::mallctl(
                name.as_ptr().cast(),
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
                null_mut(),
                0,
            )
        };
        (rc == 0 && len == size_of::<T>()).then_some(value)
    }

    pub(super) fn current() -> Option<Thread> {
        let allocated = ctl(b"thread.allocatedp\0", null_mut::<u64>())?;
        let deallocated = ctl(b"thread.deallocatedp\0", null_mut::<u64>())?;
        (!allocated.is_null() && !deallocated.is_null()).then_some(Thread {
            allocated,
            deallocated,
        })
    }

    pub(super) fn reset_peak() {
        // SAFETY: a NUL-terminated name, with no value read or written.
        let _ = unsafe {
            tikv_jemalloc_sys::mallctl(
                b"thread.peak.reset\0".as_ptr().cast(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
    }

    pub(super) fn peak() -> Option<u64> {
        ctl(b"thread.peak.read\0", 0_u64)
    }

    fn load(counter: *mut u64) -> u64 {
        // SAFETY: jemalloc hands out an aligned pointer to a live u64 in the
        // thread's state; the caller holds the span invariant above. The owner
        // writes it with plain 64-bit stores, so a relaxed load observes either
        // the old or the new value.
        unsafe { AtomicU64::from_ptr(counter) }.load(Ordering::Relaxed)
    }

    impl Thread {
        pub(super) fn allocated(self) -> u64 {
            load(self.allocated)
        }
        pub(super) fn deallocated(self) -> u64 {
            load(self.deallocated)
        }
    }
}

#[cfg(not(all(feature = "jemalloc", not(target_env = "msvc"))))]
mod counters {
    /// No allocator counters on this build: every figure is unknown.
    #[derive(Clone, Copy)]
    pub(super) enum Thread {}

    pub(super) fn current() -> Option<Thread> {
        None
    }
    pub(super) fn reset_peak() {}
    pub(super) fn peak() -> Option<u64> {
        None
    }
    impl Thread {
        pub(super) fn allocated(self) -> u64 {
            match self {}
        }
        pub(super) fn deallocated(self) -> u64 {
            match self {}
        }
    }
}

/// Counter values at the start of a span.
#[derive(Clone, Copy)]
struct Base {
    thread: counters::Thread,
    allocated: u64,
    deallocated: u64,
}

impl Base {
    fn now() -> Option<Self> {
        counters::current().map(|thread| Self {
            thread,
            allocated: thread.allocated(),
            deallocated: thread.deallocated(),
        })
    }

    fn allocated_since(self) -> u64 {
        self.thread.allocated().saturating_sub(self.allocated)
    }

    /// Bytes allocated and not freed since the start; negative when the span
    /// freed more than it allocated.
    fn net_since(self) -> i64 {
        let allocated = self.allocated_since();
        let freed = self.thread.deallocated().saturating_sub(self.deallocated);
        i64::try_from(allocated)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::try_from(freed).unwrap_or(i64::MAX))
    }
}

thread_local! {
    /// The outermost open span on this thread.
    static CURRENT: std::cell::Cell<Option<Base>> = const { std::cell::Cell::new(None) };
}

/// Allocation on this thread since its outermost open span began, or `None`
/// outside a span or without allocator counters.
pub(crate) fn thread_usage() -> Option<Usage> {
    let base = CURRENT.get()?;
    Some(Usage {
        alloc_bytes_total: base.allocated_since(),
        peak_alloc_bytes: counters::peak().unwrap_or(0),
    })
}

/// One request's accounting, shared by its HTTP future and its worker spans.
pub(crate) struct Slot {
    key: u64,
    request_id: u64,
    client: String,
    task: String,
    endpoint: String,
    started: Instant,
    http_open: AtomicBool,
    state: Mutex<SlotState>,
}

#[derive(Default)]
struct SlotState {
    next_span: u64,
    live: Vec<(u64, Base)>,
    finished: Option<Usage>,
}

impl SlotState {
    /// Finished spans plus live allocation so far, and live net allocation.
    fn so_far(&self) -> (Option<u64>, Option<i64>) {
        let live_alloc: u64 = self.live.iter().map(|(_, b)| b.allocated_since()).sum();
        let live_net =
            (!self.live.is_empty()).then(|| self.live.iter().map(|(_, b)| b.net_since()).sum());
        let total = match (self.finished, self.live.is_empty()) {
            (None, true) => None,
            (finished, _) => Some(
                finished
                    .map_or(0, |u| u.alloc_bytes_total)
                    .saturating_add(live_alloc),
            ),
        };
        (total, live_net)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

type Registry = Mutex<std::collections::BTreeMap<u64, Weak<Slot>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

impl Drop for Slot {
    fn drop(&mut self) {
        lock(registry()).remove(&self.key);
    }
}

tokio::task_local! {
    static SLOT: Arc<Slot>;
}

/// The accounting slot of the request this task serves, if any.
pub(crate) fn current() -> Option<Arc<Slot>> {
    SLOT.try_with(Arc::clone).ok()
}

/// The HTTP side of a request's accounting. Dropping it marks the HTTP future
/// gone; the slot stays registered while a worker span still runs.
pub(crate) struct Registration(Arc<Slot>);

impl Registration {
    pub(crate) fn begin(request_id: u64, client: &str, task: &str, endpoint: &str) -> Self {
        static KEYS: AtomicU64 = AtomicU64::new(0);
        let slot = Arc::new(Slot {
            key: KEYS.fetch_add(1, Ordering::Relaxed),
            request_id,
            client: client.to_owned(),
            task: task.to_owned(),
            endpoint: endpoint.to_owned(),
            started: Instant::now(),
            http_open: AtomicBool::new(true),
            state: Mutex::default(),
        });
        lock(registry()).insert(slot.key, Arc::downgrade(&slot));
        Self(slot)
    }

    /// Run `future` with this request's slot visible to [`current`].
    pub(crate) fn scope<F: Future>(&self, future: F) -> impl Future<Output = F::Output> {
        SLOT.scope(self.0.clone(), future)
    }

    /// Add `request_alloc_bytes` (allocated by this request's worker spans,
    /// running ones included) and `request_peak_alloc_bytes` (highest
    /// finished-span high-water) to a `request_complete` record. Both are null
    /// when no worker span ran or the build has no allocator counters.
    pub(crate) fn annotate(&self, log: &mut Value) {
        let state = lock(&self.0.state);
        let (total, _) = state.so_far();
        log["request_alloc_bytes"] = json!(total);
        log["request_peak_alloc_bytes"] = json!(state.finished.map(|u| u.peak_alloc_bytes));
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.0.http_open.store(false, Ordering::Relaxed);
    }
}

/// Allocation accounting for one stretch of request work on this thread.
/// Fold its usage into the request's slot when dropped.
pub(crate) struct Span {
    slot: Option<Arc<Slot>>,
    id: u64,
    base: Option<Base>,
    outermost: bool,
    _thread_bound: PhantomData<*const ()>,
}

impl Span {
    pub(crate) fn begin(slot: Option<Arc<Slot>>) -> Self {
        let outermost = CURRENT.get().is_none();
        if outermost {
            counters::reset_peak();
        }
        let base = Base::now();
        if outermost {
            CURRENT.set(base);
        }
        let id = match (&slot, base) {
            (Some(slot), Some(base)) => {
                let mut state = lock(&slot.state);
                state.next_span += 1;
                let id = state.next_span;
                state.live.push((id, base));
                id
            }
            _ => 0,
        };
        Self {
            slot,
            id,
            base,
            outermost,
            _thread_bound: PhantomData,
        }
    }

    /// Allocation since this span began. A nested span reports the enclosing
    /// span's high-water, an upper bound on its own.
    pub(crate) fn usage(&self) -> Option<Usage> {
        let base = self.base?;
        Some(Usage {
            alloc_bytes_total: base.allocated_since(),
            peak_alloc_bytes: counters::peak().unwrap_or(0),
        })
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let usage = self.usage();
        if let Some(slot) = &self.slot {
            let mut state = lock(&slot.state);
            state.live.retain(|(id, _)| *id != self.id);
            if let Some(usage) = usage {
                state.finished = Some(state.finished.map_or(usage, |u| u.fold(usage)));
            }
        }
        if self.outermost {
            CURRENT.set(None);
        }
    }
}

/// One `request_inflight_snapshot` record per registered request, or one
/// record with a null `request_id` when nothing is in flight.
pub(crate) fn snapshot(rss_bytes: u64, threshold_bytes: u64) -> Vec<Value> {
    // Upgrade under the registry lock, use and drop outside it: the last Arc
    // dropping here runs Slot::drop, which takes the registry lock.
    let slots: Vec<Arc<Slot>> = lock(registry())
        .values()
        .filter_map(Weak::upgrade)
        .collect();
    let common = json!({
        "event": "request_inflight_snapshot",
        "timestamp": quipu::time::now_iso(),
        "server_process_id": std::process::id(),
        "rss_bytes": rss_bytes,
        "threshold_bytes": threshold_bytes,
        "inflight_requests": slots.len(),
    });
    if slots.is_empty() {
        let mut record = common;
        record["request_id"] = Value::Null;
        return vec![record];
    }
    slots
        .iter()
        .map(|slot| {
            let state = lock(&slot.state);
            let (total, net) = state.so_far();
            let mut record = common.clone();
            record["request_id"] = json!(slot.request_id);
            record["client"] = json!(slot.client);
            record["task"] = json!(slot.task);
            record["endpoint"] = json!(slot.endpoint);
            record["elapsed_ms"] = json!(slot.started.elapsed().as_millis());
            record["http_open"] = json!(slot.http_open.load(Ordering::Relaxed));
            record["live_workers"] = json!(state.live.len());
            record["alloc_bytes_so_far"] = json!(total);
            record["live_net_alloc_bytes"] = json!(net);
            record["finished_peak_alloc_bytes"] = json!(state.finished.map(|u| u.peak_alloc_bytes));
            record
        })
        .collect()
}

/// Rate-limited threshold check: snapshot records when `rss_bytes` is at or
/// over `threshold_bytes` and no snapshot was taken in the last interval.
pub(crate) fn watch_tick(
    rss_bytes: u64,
    threshold_bytes: u64,
    now: Instant,
    last: &mut Option<Instant>,
) -> Vec<Value> {
    if threshold_bytes == 0 || rss_bytes < threshold_bytes {
        return Vec::new();
    }
    if last.is_some_and(|at| now.saturating_duration_since(at) < SNAPSHOT_INTERVAL) {
        return Vec::new();
    }
    *last = Some(now);
    snapshot(rss_bytes, threshold_bytes)
}

/// Start the resident-memory watcher. A plain thread, not a reactor task, so a
/// starved reactor cannot delay the record that names an excursion's requests.
/// A threshold of 0 disables it.
pub(crate) fn start_watcher(threshold_bytes: u64) {
    if threshold_bytes == 0 {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("quipu-rss-watch".into())
        .spawn(move || {
            let mut last = None;
            loop {
                std::thread::sleep(SAMPLE_INTERVAL);
                let (rss, _) = quipu::metrics::process_memory();
                for record in watch_tick(rss, threshold_bytes, Instant::now(), &mut last) {
                    eprintln!("{record}");
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("warning: in-flight memory snapshots disabled: {error}");
    }
}

#[cfg(test)]
#[path = "request_alloc_tests.rs"]
mod tests;
