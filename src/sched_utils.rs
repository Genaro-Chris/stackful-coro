use core::{
    error::Error,
    fmt::{self, Display, Formatter},
    time::Duration,
};

use crate::{
    fiber_utils::{FiberID, FiberPriority},
    scheduler::Scheduler,
    task::Task,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepCancellationError;

impl Display for SleepCancellationError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("sleep was cancelled")
    }
}

impl Error for SleepCancellationError {}

impl Scheduler {
    /// Public API: Spawn a new task into the scheduler from inside a fiber
    pub fn spawn<T, Func: FnOnce() -> T>(priority: FiberPriority, f: Func) -> Task<T> {
        Scheduler::as_static_mut().spawn_task(priority, f)
    }

    /// Public API: Spawn a new task into the scheduler from inside a fiber inheriting
    /// tasklocal and is the child task of the current fiber
    pub fn spawn_async<T, Func: FnOnce() -> T>(f: Func) -> Task<T> {
        let scheduler = Scheduler::as_static_mut();
        let priority = scheduler
            .priority_of_current_sched()
            .expect("Called outside fiber");
        scheduler.spawn_child_task(priority, f)
    }

    /// Public API: Spawn a new task into the scheduler from inside a fiber without inheriting
    /// tasklocal and not the child task of the current fiber
    pub fn spawn_detached<T, Func: FnOnce() -> T>(priority: FiberPriority, f: Func) -> Task<T> {
        Scheduler::as_static_mut().spawn_non_child_task(priority, f)
    }

    /// Public API: Yield current fiber cooperatively without sleeping
    pub fn yield_now() {
        let sched = Scheduler::as_static_mut();
        let id = sched.current_id_sched().expect("Called outside fiber");
        sched.yield_from_sched(id);
    }

    /// Public API: Sleep current fiber in pure userspace for `us` microseconds
    /// Returns `Err(SleepCancellationError)` if the fiber was cancelled before or during the sleep.
    pub fn sleep_for(us: Duration) -> Result<(), SleepCancellationError> {
        let sched = Scheduler::as_static_mut();
        let id = sched.current_id_sched().expect("Called outside fiber");
        sched.sleep_for_sched(id, us)
    }

    /// Public API: Runs the scheduler so the fibers can start running
    pub(crate) fn run() {
        Scheduler::as_static_mut().run_sched();
    }
}

#[derive(Debug)]
pub struct UnsafeCurrentFiber {
    id: FiberID,
    priority: FiberPriority,
}

impl UnsafeCurrentFiber {
    fn new() -> Option<Self> {
        let sched = Scheduler::as_static_mut();
        let id = sched.current_id_sched()?;
        let priority = sched.priority_of_current_sched()?;
        Some(Self { id, priority })
    }

    pub fn get_id(&self) -> FiberID {
        self.id
    }

    pub fn get_priority(&self) -> FiberPriority {
        self.priority
    }

    pub fn is_cancelled(&self) -> bool {
        let sched = Scheduler::as_static_mut();
        sched
            .get_fiber_at_sched(self.id)
            .map(|f| f.is_cancelled())
            .unwrap_or(false)
    }
}

pub fn get_unsafe_current_fiber() -> Option<UnsafeCurrentFiber> {
    UnsafeCurrentFiber::new()
}
