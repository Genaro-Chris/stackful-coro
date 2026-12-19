use core::time::Duration;

use crate::{
    fiber::Fiber,
    fiber_utils::{FiberID, FiberPriority},
    scheduler::Scheduler,
    task::Task,
};

impl Scheduler {
    /// Public API: Spawn a new task into the scheduler from inside a fiber
    pub fn spawn<T, Func: FnOnce() -> T>(priority: FiberPriority, f: Func) -> Option<Task<T>> {
        Scheduler::as_static_mut().spawn_sched(priority, f)
    }

    /// Public API: Yield current fiber cooperatively without sleeping
    pub fn yield_now() {
        let id = Scheduler::current_id().expect("Called outside fiber");
        Scheduler::as_static_mut().yield_from_sched(id);
    }

    pub fn cancel_fiber() {
        let id = Scheduler::current_id().expect("Called outside fiber");
        Scheduler::as_static_mut().cancel_fiber_sched(id);
    }

    /// Public API: Yield current fiber cooperatively without sleeping
    pub fn is_cancelled() -> Option<bool> {
        let id = Scheduler::current_id().expect("Called outside fiber");
        Scheduler::as_static_mut().is_cancelled_sched(id)
    }

    /// Public API: Get current running fiber, if any. Returns `None` if called outside a fiber.
    pub fn current_fiber<'a>() -> Option<&'a Fiber> {
        Scheduler::current_fiber_sched()
    }

    /// Public API: Get current running fiber, if any. Returns `None` if called outside a fiber.
    pub fn current_mut_fiber<'a>() -> Option<&'a mut Fiber> {
        Scheduler::current_mut_fiber_sched()
    }

    /// Return the ID of the currently executing fiber.
    pub fn current_id() -> Option<FiberID> {
        Scheduler::as_static_mut().current_id_sched()
    }

    /// Return the parent ID of the given fiber, if any.
    pub fn parent_of(id: FiberID) -> Option<FiberID> {
        Scheduler::as_static_mut().get_at(id).and_then(|f| f.parent)
    }

    /// Return the task-local parent ID of the given fiber, if any.
    pub(crate) fn task_local_parent_of(id: FiberID) -> Option<FiberID> {
        Scheduler::as_static_mut().task_local_parent_of_sched(id)
    }

    /// Return the parent ID of the currently executing fiber, if any.
    pub fn current_parent() -> Option<FiberID> {
        let id = Self::current_id()?;
        Self::parent_of(id)
    }

    /// Public API: Sleep current fiber in pure userspace for `us` microseconds
    pub fn sleep_for(us: Duration) {
        let id = Scheduler::current_id().expect("Called outside fiber");
        Scheduler::as_static_mut().sleep_for_sched(id, us);
    }

    /// Suspend current fiber cooperatively until explicitly woken up
    pub fn suspend_current() {
        let id = Scheduler::current_id().expect("Called outside fiber");
        Scheduler::as_static_mut().suspend_sched(id);
    }

    /// Suspend current fiber cooperatively until explicitly woken up
    pub fn suspend_fiber(id: FiberID) {
        Scheduler::as_static_mut().suspend_sched(id);
    }

    /// Wake a suspended fiber by id and priority, re-enqueuing it into the ready queue
    pub fn wake_fiber(id: FiberID, priority: FiberPriority) {
        Scheduler::as_static_mut().resume_fiber_sched(id, priority);
    }

    /// Return priority of the currently executing fiber
    pub fn current_priority() -> Option<FiberPriority> {
        let sched = Scheduler::as_static_mut();
        let id = sched.current_id_sched()?;
        sched.get_at(id).map(|f| f.priority)
    }

    /// Return priority of the given fiber by ID
    pub fn priority_of(id: FiberID) -> Option<FiberPriority> {
        Scheduler::as_static_mut().get_at(id).map(|f| f.priority)
    }

    /// Public API: Runs the scheduler so the fibers can start running
    pub(crate) fn run() {
        Scheduler::as_static_mut().run_sched();
    }
}
