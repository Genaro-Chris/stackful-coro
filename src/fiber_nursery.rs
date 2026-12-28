use core::{
    alloc::{Allocator, Layout},
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

use crate::{
    allocator::ALLOCATOR,
    cont_utils::{Termination, YieldResult},
    defer,
    fiber_utils::{FiberID, FiberPriority},
    sched_utils::get_unsafe_current_fiber,
    scheduler::Scheduler,
    task::Task,
    vecdeque::VecDeque,
};

pub struct Nursery<GrpResult> {
    nursery_id: FiberID,
    cont: AsyncStreamContinuation<GrpResult>,
}

impl<GrpResult> Nursery<GrpResult> {
    fn new(current_id: FiberID) -> Self {
        Self {
            nursery_id: current_id,
            cont: AsyncStreamContinuation::new(),
        }
    }

    pub fn cancel(&mut self) {
        let scheduler = Scheduler::as_static_mut();
        let Some(fiber) = scheduler.get_mut_fiber_at_sched(self.nursery_id) else {
            return;
        };
        fiber.cancel();
    }
}

impl<GrpResult: 'static> Nursery<GrpResult> {
    pub fn add_task<F: FnOnce() -> GrpResult + 'static>(
        &mut self,
        priority: FiberPriority,
        func: F,
    ) {
        let mut cont = self.cont.clone();

        let scheduleruler = Scheduler::as_static_mut();

        cont.start();

        scheduleruler.spawn_child_task_to(self.nursery_id, priority, move || {
            let res = func();
            cont.yield_with(res);
        });
    }

    pub fn add_task_unless_cancelled<F: FnOnce() -> GrpResult + 'static>(
        &mut self,
        priority: FiberPriority,
        func: F,
    ) {
        let scheduler = Scheduler::as_static_mut();

        let Some(fiber) = scheduler.get_mut_fiber_at_sched(self.nursery_id) else {
            return;
        };

        if fiber.is_cancelled() {
            return;
        }

        let mut cont = self.cont.clone();

        cont.start();

        scheduler.spawn_child_task_to(self.nursery_id, priority, move || {
            let res = func();
            cont.yield_with(res);
        });
    }
}

impl<GrpResult> Nursery<GrpResult> {
    pub fn wait_for_all(&self) {
        let scheduler = Scheduler::as_static_mut();
        let Some(fiber) = scheduler.get_mut_fiber_at_sched(self.nursery_id) else {
            return;
        };
        let parent_id = fiber.parent.unwrap_or(self.nursery_id);
        fiber.wait_for_children(parent_id);
    }

    pub fn next(&mut self) -> Option<GrpResult> {
        self.cont.next()
    }
}

impl<GrpResult> Drop for Nursery<GrpResult> {
    fn drop(&mut self) {
        self.cont.finish();
    }
}

pub fn with_fiber_nursery<F, GR, R>(priority: FiberPriority, func: F) -> Task<R>
where
    F: FnOnce(&mut Nursery<GR>) -> R,
{
    let scheduler = Scheduler::as_static_mut();
    scheduler.spawn_child_task(priority, || {
        let Some(current_fiber) = get_unsafe_current_fiber() else {
            panic!()
        };
        let mut nursery = Nursery::<GR>::new(current_fiber.get_id());
        func(&mut nursery)
    })
}

const STATE_EMPTY: u8 = 0;
const STATE_NONEMPTY: u8 = 1;
const STATE_CONSUMED: u8 = 2;
const STATE_SUSPENDED: u8 = 3;

struct ContinuationInner<T> {
    state: AtomicU8,
    total_ref_count: AtomicUsize,
    pending_count: AtomicUsize, // used when split into AsyncStream / AsyncStreamContinuation
    fiber_id: Option<FiberID>,
    fallback_priority: Option<FiberPriority>,
    termination_status: Option<Termination>,
    waiter_alive: AtomicBool,
    result: VecDeque<T>,
}

/// A checked interface for interfacing between synchronous/callback-based code
/// and cooperative fiber suspension, modeled after Swift's `AsyncStreamContinuation`.
///
/// A `AsyncStreamContinuation` must be resumed **exactly once**:
/// - Resuming more than once (via cloned handles) panics at runtime.
/// - Dropping all handles without resuming panics at runtime as a continuation leak.
struct AsyncStreamContinuation<T> {
    inner: NonNull<ContinuationInner<T>>,
}

unsafe impl<T> Send for AsyncStreamContinuation<T> {}
unsafe impl<T> Sync for AsyncStreamContinuation<T> {}

#[inline]
fn alloc_inner<T>(
    fiber_id: Option<FiberID>,
    fallback_priority: Option<FiberPriority>,
) -> NonNull<ContinuationInner<T>> {
    let layout = Layout::new::<ContinuationInner<T>>();
    let raw = ALLOCATOR
        .allocate(layout)
        .unwrap()
        .as_ptr()
        .cast::<ContinuationInner<T>>();
    let ptr = NonNull::new(raw).expect("Failed to allocate AsyncStreamContinuation storage");
    unsafe {
        ptr.as_ptr().write(ContinuationInner {
            state: AtomicU8::new(STATE_EMPTY),
            total_ref_count: AtomicUsize::new(1),
            fiber_id,
            termination_status: None,
            pending_count: AtomicUsize::new(0),
            fallback_priority,
            waiter_alive: AtomicBool::new(true),
            result: VecDeque::new(),
        });
    }
    ptr
}

#[inline]
unsafe fn dealloc_inner<T>(mut ptr: NonNull<ContinuationInner<T>>) {
    unsafe {
        let inner = ptr.as_mut();
        if inner.state.load(Ordering::Acquire) == STATE_CONSUMED
            && inner.termination_status.is_some()
        {
            // The waiter unwound before taking the value; drop it here so it does not leak.
            inner.result.clear();
        }
        wake_waiter(inner);
        core::ptr::drop_in_place(ptr.as_ptr());
        ALLOCATOR.deallocate(ptr.cast(), Layout::new::<ContinuationInner<T>>());
    }
}

#[inline]
fn wake_waiter<T>(inner: &ContinuationInner<T>) {
    let scheduler = Scheduler::as_static_mut();
    if inner.waiter_alive.load(Ordering::Acquire) {
        let (Some(id), Some(fallback_priority)) = (inner.fiber_id, inner.fallback_priority) else {
            return;
        };
        scheduler.resume_fiber_sched(id, fallback_priority);
    }
}

impl<T> AsyncStreamContinuation<T> {
    fn new() -> Self {
        let scheduler = Scheduler::as_static_mut();
        let inner = alloc_inner::<T>(
            scheduler.current_id_sched(),
            scheduler.priority_of_current_sched(),
        );
        Self { inner }
    }
}

impl<T> AsyncStreamContinuation<T> {
    fn start(&self) {
        unsafe {
            self.inner
                .as_ref()
                .pending_count
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Resume the fiber awaiting the continuation with a `Result`.
    #[track_caller]
    fn yield_with(&mut self, result: T) -> YieldResult<T> {
        let inner = unsafe { self.inner.as_mut() };

        let mut state = inner.state.load(Ordering::Acquire);
        if state == STATE_CONSUMED {
            return YieldResult::Terminated;
        }

        if let Err(dropped) = inner.result.try_push_back(result) {
            return YieldResult::Dropped(dropped);
        }

        state = inner.state.load(Ordering::Acquire);

        loop {
            if state == STATE_CONSUMED {
                inner.result.pop_back();
                return YieldResult::Terminated;
            }

            if state == STATE_NONEMPTY {
                return YieldResult::Enqueued;
            }

            match inner.state.compare_exchange(
                state,
                STATE_NONEMPTY,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    if state == STATE_EMPTY || state == STATE_SUSPENDED {
                        wake_waiter(inner);
                    }
                    return YieldResult::Enqueued;
                }
                Err(actual) => {
                    if actual == STATE_CONSUMED {
                        inner.result.pop_back();
                        return YieldResult::Terminated;
                    }
                }
            }
            state = inner.state.load(Ordering::Acquire);
        }
    }
}

impl<T> Clone for AsyncStreamContinuation<T> {
    fn clone(&self) -> Self {
        let inner = unsafe { self.inner.as_ref() };
        inner.total_ref_count.fetch_add(1, Ordering::Relaxed);
        Self { inner: self.inner }
    }
}

impl<T> Drop for AsyncStreamContinuation<T> {
    fn drop(&mut self) {
        let inner = unsafe { self.inner.as_ref() };
        let prev_handles = inner.total_ref_count.fetch_sub(1, Ordering::AcqRel);
        let is_last_handle = prev_handles == 1;

        if is_last_handle {
            unsafe {
                dealloc_inner(self.inner);
            }
        }
    }
}

impl<T> AsyncStreamContinuation<T> {
    fn finish(&mut self) {
        let inner = unsafe { self.inner.as_mut() };
        if inner.termination_status.is_none() {
            inner.termination_status.replace(Termination::Finished);
            inner.state.store(STATE_CONSUMED, Ordering::Release);
            wake_waiter(inner);
        }
    }

    /// Suspends the current fiber until the `AsyncStreamContinuation` passed to `body`
    /// is resumed with a `Result<T>`.
    ///
    /// If `body` resumes the continuation synchronously before returning, the fiber
    /// continues immediately without suspending.
    #[track_caller]
    fn next(&mut self) -> Option<T> {
        let scheduler = Scheduler::as_static_mut();
        let fiber = scheduler
            .current_fiber_sched()
            .expect("next called outside fiber context");

        let id = fiber.id;
        let priority = fiber.priority;

        let inner = unsafe { self.inner.as_mut() };
        inner.fallback_priority.replace(priority);
        inner.fiber_id.replace(id);

        let _df = defer!(&inner.pending_count; |inn| {
            inn.fetch_sub(1, Ordering::Relaxed);
        });

        loop {
            let state = inner.state.load(Ordering::Acquire);
            match state {
                STATE_EMPTY => {
                    if inner
                        .state
                        .compare_exchange(
                            STATE_EMPTY,
                            STATE_SUSPENDED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        if inner.pending_count.load(Ordering::Relaxed) == 0 {
                            return None;
                        }
                        scheduler.suspend_sched(id);
                    }
                }
                STATE_SUSPENDED => {
                    scheduler.yield_from_sched(id);
                }
                STATE_NONEMPTY => {
                    let result = inner.result.pop_front();
                    if inner.result.is_empty() {
                        inner.state.store(
                            if inner.termination_status.is_some() {
                                STATE_CONSUMED
                            } else {
                                STATE_EMPTY
                            },
                            Ordering::Release,
                        );
                    }
                    return result;
                }
                STATE_CONSUMED => {
                    // Drain values produced before finish/cancel before ending.
                    if let Some(result) = inner.result.pop_front() {
                        return Some(result);
                    }
                    return None;
                }
                other => {
                    panic!(
                        "CONTINUATION MISUSE: AsyncStreamContinuation entered invalid state {other}"
                    );
                }
            }
        }
    }
}
