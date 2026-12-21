use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    convert::Infallible,
    fmt,
    mem::MaybeUninit,
    panic::Location,
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

use crate::{
    allocator::ALLOCATOR,
    fiber_utils::{FiberID, FiberPriority},
    scheduler::Scheduler,
};

const STATE_PENDING: u8 = 0;
const STATE_SUSPENDED: u8 = 1;
const STATE_RESUMING: u8 = 2;
const STATE_RESUMED: u8 = 3;
const STATE_CONSUMED: u8 = 4;
const STATE_LEAKED: u8 = 5;

struct ContinuationInner<Success, ErrorType> {
    state: AtomicU8,
    handle_count: AtomicUsize,
    total_refs: AtomicUsize,
    fiber_id: FiberID,
    fallback_priority: FiberPriority,
    waiter_alive: AtomicBool,
    created_at: &'static Location<'static>,
    result: UnsafeCell<MaybeUninit<Result<Success, ErrorType>>>,
}

/// A checked interface for interfacing between synchronous/callback-based code
/// and cooperative fiber suspension, modeled after Swift's `CheckedContinuation`.
///
/// A `CheckedContinuation` must be resumed **exactly once**:
/// - Resuming more than once (via cloned handles) panics at runtime.
/// - Dropping all handles without resuming panics at runtime as a continuation leak.
pub struct CheckedContinuation<Success, ErrorType = Infallible> {
    inner: NonNull<ContinuationInner<Success, ErrorType>>,
    consumed: bool,
}

/// Alias matching the original module naming.
pub type Continuation<Success, ErrorType = Infallible> = CheckedContinuation<Success, ErrorType>;

unsafe impl<Success: Send, ErrorType: Send> Send for CheckedContinuation<Success, ErrorType> {}
unsafe impl<Success: Send, ErrorType: Send> Sync for CheckedContinuation<Success, ErrorType> {}

#[inline]
fn alloc_inner<Success, ErrorType>(
    fiber_id: FiberID,
    fallback_priority: FiberPriority,
    created_at: &'static Location<'static>,
) -> NonNull<ContinuationInner<Success, ErrorType>> {
    let layout = Layout::new::<ContinuationInner<Success, ErrorType>>();
    let raw = unsafe { ALLOCATOR.alloc(layout) }.cast::<ContinuationInner<Success, ErrorType>>();
    let ptr = NonNull::new(raw).expect("Failed to allocate CheckedContinuation storage");
    unsafe {
        ptr.as_ptr().write(ContinuationInner {
            state: AtomicU8::new(STATE_PENDING),
            handle_count: AtomicUsize::new(1),
            total_refs: AtomicUsize::new(2), // 1 for WaiterGuard + 1 for CheckedContinuation
            fiber_id,
            fallback_priority,
            waiter_alive: AtomicBool::new(true),
            created_at,
            result: UnsafeCell::new(MaybeUninit::uninit()),
        });
    }
    ptr
}

#[inline]
unsafe fn dealloc_inner<Success, ErrorType>(ptr: NonNull<ContinuationInner<Success, ErrorType>>) {
    unsafe {
        if ptr.as_ref().state.load(Ordering::Acquire) == STATE_RESUMED {
            // The waiter unwound before taking the value; drop it here so it does not leak.
            (*ptr.as_ref().result.get()).assume_init_drop();
        }
        core::ptr::drop_in_place(ptr.as_ptr());
        ALLOCATOR.dealloc(
            ptr.as_ptr().cast(),
            Layout::new::<ContinuationInner<Success, ErrorType>>(),
        );
    }
}

#[inline]
fn wake_waiter<Success, ErrorType>(inner: &ContinuationInner<Success, ErrorType>) {
    let scheduler = Scheduler::as_static_mut();
    if inner.waiter_alive.load(Ordering::Acquire) {
        let priority = scheduler.priority_of_sched(inner.fiber_id).unwrap_or(inner.fallback_priority);
        scheduler.resume_fiber_sched(inner.fiber_id, priority);
    }
}

#[inline]
fn drop_waiter<Success, ErrorType>(inner: &ContinuationInner<Success, ErrorType>) {
    inner.waiter_alive.store(false, Ordering::Release);
    if inner.total_refs.fetch_sub(1, Ordering::AcqRel) == 1 {
        unsafe {
            if inner.state.load(Ordering::Acquire) == STATE_RESUMED {
                // The waiter unwound before taking the value; drop it here so it does not leak.
                (*inner.result.get()).assume_init_drop();
            }
        }
    }
}

impl<Success, ErrorType> CheckedContinuation<Success, ErrorType> {
    pub fn new(
        fiber_id: FiberID,
        fallback_priority: FiberPriority,
        created_at: &'static Location<'static>,
    ) -> Self {
        let inner = alloc_inner::<Success, ErrorType>(fiber_id, fallback_priority, created_at);
        Self {
            inner,
            consumed: false,
        }
    }
}

impl<Success, ErrorType> CheckedContinuation<Success, ErrorType> {
    /// Returns the ID of the fiber awaiting this continuation.
    pub(crate) fn fiber_id(&self) -> FiberID {
        unsafe { self.inner.as_ref().fiber_id }
    }

    /// Returns `true` if this continuation has already been resumed.
    pub fn is_resumed(&self) -> bool {
        let state = unsafe { self.inner.as_ref().state.load(Ordering::Acquire) };
        matches!(state, STATE_RESUMED | STATE_CONSUMED)
    }

    /// Resume the fiber awaiting the continuation with a `Result`.
    #[track_caller]
    pub fn resume_with(mut self, result: Result<Success, ErrorType>) {

        // Mark consumed first so `Drop` will not misreport a leak if we panic on misuse.
        self.consumed = true;
        let inner = unsafe { self.inner.as_ref() };

        let prev_state = loop {
            let cur = inner.state.load(Ordering::Acquire);
            match cur {
                STATE_PENDING | STATE_SUSPENDED => {
                    if inner
                        .state
                        .compare_exchange_weak(
                            cur,
                            STATE_RESUMING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        break cur;
                    }
                }
                STATE_RESUMING | STATE_RESUMED | STATE_CONSUMED => {
                    panic!(
                        "CONTINUATION MISUSE: CheckedContinuation (created at {}) resumed more than once (at {})",
                        inner.created_at,
                        Location::caller()
                    );
                }
                STATE_LEAKED => {
                    panic!(
                        "CONTINUATION MISUSE: CheckedContinuation (created at {}) resumed after already leaking (at {})",
                        inner.created_at,
                        Location::caller()
                    );
                }
                other => {
                    panic!(
                        "CONTINUATION MISUSE: CheckedContinuation (created at {}) has invalid state {}",
                        inner.created_at, other
                    );
                }
            }
        };

        unsafe {
            (*inner.result.get()).write(result);
        }
        inner.state.store(STATE_RESUMED, Ordering::Release);

        if prev_state == STATE_SUSPENDED {
            wake_waiter(inner);
        }
    }
}

impl<Success> CheckedContinuation<Success, Infallible> {
    /// Resume the fiber awaiting the continuation by returning a value.
    #[track_caller]
    pub fn resume_returning(self, value: Success) {
        self.resume_with(Ok(value));
    }
}

mod private {
    use core::convert::Infallible;

    pub trait NotInfallible<Marker = ()> {}

    impl<T: ?Sized> NotInfallible<()> for T {}

    struct Ambiguous;
    impl NotInfallible<Ambiguous> for Infallible {}

    pub trait CanThrow {}

    impl<T: ?Sized> CanThrow for T where T: NotInfallible {}
}

pub use private::CanThrow;

impl<Success, ErrorType> CheckedContinuation<Success, ErrorType>
where
    ErrorType: CanThrow,
{
    /// Resume the fiber awaiting the continuation by throwing an error.
    #[track_caller]
    pub fn resume_throwing(self, error: ErrorType) {
        self.resume_with(Err(error));
    }
}

impl<ErrorType> CheckedContinuation<(), ErrorType> {
    /// Resume the fiber awaiting a `()` continuation without a value.
    #[track_caller]
    pub fn resume(self) {
        self.resume_with(Ok(()));
    }
}

impl<Success, ErrorType> Clone for CheckedContinuation<Success, ErrorType> {
    fn clone(&self) -> Self {
        let inner = unsafe { self.inner.as_ref() };
        inner.handle_count.fetch_add(1, Ordering::Relaxed);
        inner.total_refs.fetch_add(1, Ordering::Relaxed);
        Self {
            inner: self.inner,
            consumed: false,
        }
    }
}

impl<Success, ErrorType> Drop for CheckedContinuation<Success, ErrorType> {
    fn drop(&mut self) {
        let inner = unsafe { self.inner.as_ref() };
        let prev_handles = inner.handle_count.fetch_sub(1, Ordering::AcqRel);
        let is_last_handle = prev_handles == 1;
        let created_at = inner.created_at;

        let mut leaked = false;

        if !self.consumed && is_last_handle {
            loop {
                let state = inner.state.load(Ordering::Acquire);
                match state {
                    STATE_PENDING | STATE_SUSPENDED => {
                        if inner
                            .state
                            .compare_exchange_weak(
                                state,
                                STATE_LEAKED,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            if state == STATE_SUSPENDED {
                                wake_waiter(inner);
                            }
                            leaked = true;
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }

        if inner.total_refs.fetch_sub(1, Ordering::AcqRel) == 1 {
            unsafe {
                dealloc_inner(self.inner);
            }
        }

        if leaked /*&&  !std::thread::panicking() */ {
            panic!(
                "CONTINUATION MISUSE: CheckedContinuation (created at {}) was leaked without being resumed",
                created_at
            );
        }
    }
}

impl<Success, ErrorType> fmt::Debug for CheckedContinuation<Success, ErrorType> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = unsafe { self.inner.as_ref() };
        let state_str = match inner.state.load(Ordering::Acquire) {
            STATE_PENDING => "Pending",
            STATE_SUSPENDED => "Suspended",
            STATE_RESUMING => "Resuming",
            STATE_RESUMED => "Resumed",
            STATE_CONSUMED => "Consumed",
            STATE_LEAKED => "Leaked",
            _ => "Unknown",
        };
        f.debug_struct("CheckedContinuation")
            .field("fiber_id", &inner.fiber_id)
            .field("state", &state_str)
            .field("created_at", &inner.created_at)
            .finish()
    }
}

/// Suspends the current fiber until the `CheckedContinuation` passed to `body`
/// is resumed with a `Result<Success, ErrorType>`.
///
/// If `body` resumes the continuation synchronously before returning, the fiber
/// continues immediately without suspending.
#[track_caller]
pub fn with_checked_throwing_continuation<Success, ErrorType, F>(
    body: F,
) -> Result<Success, ErrorType>
where
    F: FnOnce(CheckedContinuation<Success, ErrorType>),
{
    let scheduler = Scheduler::as_static_mut();
    let current_fiber = scheduler.current_fiber_sched().expect("with_checked_throwing_continuation called outside fiber context");
    let fiber_id = current_fiber.id;
    let fallback_priority = current_fiber.priority;
    let created_at = Location::caller();

    let continuation = CheckedContinuation::new(fiber_id, fallback_priority, created_at);
    let inner_ptr = continuation.inner;

    body(continuation);

    let inner = unsafe { inner_ptr.as_ref() };

    let mut state = inner.state.load(Ordering::Acquire);
    if state == STATE_PENDING {
        match inner.state.compare_exchange(
            STATE_PENDING,
            STATE_SUSPENDED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => state = STATE_SUSPENDED,
            Err(actual) => state = actual,
        }
    }

    while state == STATE_SUSPENDED || state == STATE_RESUMING {
        if state == STATE_SUSPENDED {
            scheduler.suspend_sched(fiber_id);
        } else {
            scheduler.yield_from_sched(fiber_id);
        }
        state = inner.state.load(Ordering::Acquire);
    }

    match state {
        STATE_RESUMED => unsafe {
            let result = inner.result.replace(MaybeUninit::uninit());
            inner.state.store(STATE_CONSUMED, Ordering::Release);
            drop_waiter(inner);
            scheduler.resume_fiber_sched(fiber_id, fallback_priority);
            result.assume_init()
        },
        STATE_LEAKED => {
            drop_waiter(inner);
            panic!(
                "CONTINUATION MISUSE: CheckedContinuation (created at {}) was leaked without being resumed",
                created_at
            );
        }
        other => {
            drop_waiter(inner);
            panic!(
                "CONTINUATION MISUSE: CheckedContinuation (created at {}) entered invalid state {}",
                created_at, other
            );
        }
    }
}

/// Suspends the current fiber until the `CheckedContinuation` passed to `body`
/// is resumed with a `Success` value.
///
/// If `body` resumes the continuation synchronously before returning, the fiber
/// continues immediately without suspending.
#[track_caller]
pub fn with_checked_continuation<Success, F>(body: F) -> Success
where
    F: FnOnce(CheckedContinuation<Success, Infallible>),
{
    match with_checked_throwing_continuation::<Success, Infallible, F>(body) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}
