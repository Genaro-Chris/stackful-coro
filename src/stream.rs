use core::{
    alloc::{GlobalAlloc, Layout},
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

use crate::{
    allocator::ALLOCATOR,
    cont_utils::{BufferingPolicy, Termination, YieldResult},
    defer,
    fiber_utils::{FiberID, FiberPriority},
    fnimpl::FnImpl,
    queue::LockFreeQueue,
    scheduler::Scheduler,
};

const STATE_EMPTY: u8 = 0;
const STATE_NONEMPTY: u8 = 1;
const STATE_CONSUMED: u8 = 2;
const STATE_SUSPENDED: u8 = 3;

struct ContinuationInner<T, F = fn(())> {
    state: AtomicU8,
    handle_count: AtomicUsize,
    fiber_id: Option<FiberID>,
    fallback_priority: Option<FiberPriority>,
    termination_status: Option<Termination>,
    on_cancel: FnImpl<F>,
    waiter_alive: AtomicBool,
    buffering_policy: BufferingPolicy,
    result: LockFreeQueue<T>,
}

/// A checked interface for interfacing between synchronous/callback-based code
/// and cooperative fiber suspension, modeled after Swift's `AsyncStreamContinuation`.
///
/// A `AsyncStreamContinuation` must be resumed **exactly once**:
/// - Resuming more than once (via cloned handles) panics at runtime.
/// - Dropping all handles without resuming panics at runtime as a continuation leak.
pub struct AsyncStreamContinuation<T> {
    inner: NonNull<ContinuationInner<T>>,
}

unsafe impl<T> Send for AsyncStreamContinuation<T> {}
unsafe impl<T> Sync for AsyncStreamContinuation<T> {}

#[inline]
fn alloc_inner<T, F: FnOnce()>(
    fiber_id: Option<FiberID>,
    fallback_priority: Option<FiberPriority>,
    on_cancel: F,
    buffering_policy: BufferingPolicy,
) -> NonNull<ContinuationInner<T>> {
    let on_cancel = FnImpl::from(move |_| on_cancel());

    let layout = Layout::new::<ContinuationInner<T>>();
    let raw = unsafe { ALLOCATOR.alloc(layout) }.cast::<ContinuationInner<T>>();
    let ptr = NonNull::new(raw).expect("Failed to allocate AsyncStreamContinuation storage");
    unsafe {
        ptr.as_ptr().write(ContinuationInner {
            state: AtomicU8::new(STATE_EMPTY),
            handle_count: AtomicUsize::new(2),
            fiber_id,
            termination_status: None,
            on_cancel,
            fallback_priority,
            buffering_policy,
            waiter_alive: AtomicBool::new(true),
            result: LockFreeQueue::new(),
        });
    }
    ptr
}

#[inline]
unsafe fn dealloc_inner<T, F>(mut ptr: NonNull<ContinuationInner<T, F>>) {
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
        ALLOCATOR.dealloc(ptr.as_ptr().cast(), Layout::new::<ContinuationInner<T>>());
    }
}

#[inline]
fn wake_waiter<T, F>(inner: &ContinuationInner<T, F>) {
    if inner.waiter_alive.load(Ordering::Acquire) {
        let (Some(id), Some(fallback_priority)) = (inner.fiber_id, inner.fallback_priority) else {
            return;
        };
        let scheduler = Scheduler::as_static_mut();
        scheduler.resume_fiber_sched(id, fallback_priority);
    }
}

#[inline]
fn finish_inner<T, F>(mut ptr: NonNull<ContinuationInner<T, F>>) {
    let inner = unsafe { ptr.as_mut() };
    if inner.termination_status.is_none() {
        inner.termination_status.replace(Termination::Finished);
        inner.state.store(STATE_CONSUMED, Ordering::Release);
        wake_waiter(inner);
    }
}

#[inline]
fn clone_inner<T, F>(ptr: NonNull<ContinuationInner<T, F>>) {
    let inner = unsafe { ptr.as_ref() };
    inner.handle_count.fetch_add(1, Ordering::Relaxed);
}

#[inline]
fn reclaim_inner<T, F>(ptr: NonNull<ContinuationInner<T, F>>) -> usize {
    unsafe { ptr.as_ref() }
        .handle_count
        .fetch_sub(1, Ordering::AcqRel)
}

#[inline]
fn cancel_inner<T, F>(mut ptr: NonNull<ContinuationInner<T, F>>) {
    let inner = unsafe { ptr.as_mut() };
    if inner.termination_status.is_none() {
        inner.on_cancel.call_func(());
        inner.termination_status.replace(Termination::Cancelled);
        inner.state.store(STATE_CONSUMED, Ordering::Release);
        wake_waiter(inner);
    }
}

impl<T> AsyncStreamContinuation<T> {
    /// Resume the fiber awaiting the continuation with a `Result`.
    #[track_caller]
    pub fn yield_with(&mut self, result: T) -> YieldResult<T> {
        let inner = unsafe { self.inner.as_mut() };

        if inner.state.load(Ordering::Acquire) == STATE_CONSUMED {
            return YieldResult::Terminated;
        }

        inner.result.enqueue(result);

        match inner.buffering_policy {
            BufferingPolicy::Unbounded => {}
            BufferingPolicy::BufferingOldest(count) => {
                if inner.result.len() > count {
                    let Some(recent_item) = inner.result.pop_back() else {
                        panic!("found nothing!!!");
                    };
                    return YieldResult::Dropped(recent_item);
                }
            }
            BufferingPolicy::BufferingNewest(count) => {
                if inner.result.len() > count {
                    let Some(oldest_item) = inner.result.pop_front() else {
                        panic!("found nothing!!!");
                    };
                    return YieldResult::Dropped(oldest_item);
                }
            }
        };

        let mut state = inner.state.load(Ordering::Acquire);

        loop {
            if state == STATE_CONSUMED {
                inner.result.pop_back();
                return YieldResult::Terminated;
            }

            if state == STATE_NONEMPTY {
                return YieldResult::Enqueued;
            }

            state = inner.state.load(Ordering::Acquire);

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

impl AsyncStreamContinuation<()> {
    /// Resume the fiber awaiting a `()` continuation without a value.
    #[track_caller]
    pub fn yield_void(&mut self) {
        self.yield_with(());
    }
}

impl<T> Clone for AsyncStreamContinuation<T> {
    fn clone(&self) -> Self {
        clone_inner(self.inner);
        Self { inner: self.inner }
    }
}

impl<T> Drop for AsyncStreamContinuation<T> {
    fn drop(&mut self) {
        if reclaim_inner(self.inner) == 1 {
            unsafe { dealloc_inner(self.inner) };
        }
    }
}

impl<T> Drop for AsyncStream<T> {
    fn drop(&mut self) {
        if reclaim_inner(self.inner) == 1 {
            unsafe { dealloc_inner(self.inner) };
        }
    }
}

impl<T> AsyncStreamContinuation<T> {
    pub fn finish(self) {
        finish_inner(self.inner);
    }

    pub fn cancel(self) {
        cancel_inner(self.inner);
    }
}

pub struct AsyncStream<T> {
    inner: NonNull<ContinuationInner<T>>,
}

impl<T> AsyncStream<T> {
    fn new<F: FnOnce()>(
        buffering_policy: BufferingPolicy,
        on_cancel: F,
    ) -> (Self, AsyncStreamContinuation<T>) {
        let inner = alloc_inner::<T, F>(None, None, on_cancel, buffering_policy);
        (Self { inner }, AsyncStreamContinuation { inner })
    }

    pub fn make_stream(buffering_policy: BufferingPolicy) -> (Self, AsyncStreamContinuation<T>) {
        Self::new(buffering_policy, || {})
    }

    /// Suspends the current fiber until the `AsyncStreamContinuation` passed to `body`
    /// is resumed with a `Result<T>`.
    ///
    /// If `body` resumes the continuation synchronously before returning, the fiber
    /// continues immediately without suspending.
    #[track_caller]
    pub fn next(&mut self) -> Option<T> {
        let scheduler = Scheduler::as_static_mut();
        let current_fiber = scheduler.current_fiber_sched().expect("next called outside fiber context");
        let fiber_id = current_fiber.id;
        let fallback_priority = current_fiber.priority;

        let cont_inner = self.inner;
        let inner = unsafe { self.inner.as_mut() };
        inner.fallback_priority.replace(fallback_priority);
        inner.fiber_id.replace(fiber_id);

        let mut state = inner.state.load(Ordering::Acquire);

        if state == STATE_CONSUMED || state == STATE_NONEMPTY {
            if state == STATE_NONEMPTY {
                let result = inner.result.pop_front();
                if inner.result.len() == 0 {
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
            } else {
                return inner.result.pop_front();
            }
        }

        loop {
            if scheduler.is_cancelled_sched(fiber_id)
                .is_some_and(|f| f)
            {
                cancel_inner(cont_inner);
                return None;
            }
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
                        scheduler.suspend_sched(fiber_id);
                    }
                }
                STATE_SUSPENDED => {
                    scheduler.yield_from_sched(fiber_id);
                }
                STATE_NONEMPTY => {
                    let result = inner.result.pop_front();
                    if inner.result.len() == 0 {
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
                    return inner.result.pop_front();
                }
                other => {
                    panic!(
                        "CONTINUATION MISUSE: AsyncStreamContinuation entered invalid state {other}"
                    );
                }
            }
            state = inner.state.load(Ordering::Acquire);
        }
    }
}

impl<T> AsyncStream<T> {
    pub fn emitting(
        buffering_policy: BufferingPolicy,
        func: impl Fn(&mut AsyncStreamContinuation<T>),
    ) -> Self {
        let (stream, mut cont) = Self::new(buffering_policy, || {});
        func(&mut cont);
        stream
    }

    pub fn emit(
        priority: FiberPriority,
        buffering_policy: BufferingPolicy,
        func: impl Fn() -> Option<T>,
    ) -> Self {
        let (stream, mut cont) = Self::new(buffering_policy, || {});
        Scheduler::spawn(priority, move || {
            let _df = defer!(cont.clone(); |c| c.finish());
            while let Some(res) = func() {
                if !matches!(cont.yield_with(res), YieldResult::Enqueued) {
                    break;
                }
            }
        });
        stream
    }

    pub fn emit_with_cancel<F: FnOnce()>(
        priority: FiberPriority,
        buffering_policy: BufferingPolicy,
        func: impl Fn() -> Option<T>,
        on_cancel: F,
    ) -> Self {
        let (stream, mut cont) = Self::new(buffering_policy, on_cancel);
        Scheduler::spawn(priority, move || {
            let _df = defer!(cont.clone(); |c| c.finish());
            while let Some(res) = func() {
                if !matches!(cont.yield_with(res), YieldResult::Enqueued) {
                    break;
                }
            }
        });
        stream
    }
}
