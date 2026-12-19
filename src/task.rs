use crate::{buffer::Buffer, fiber_utils::FiberID, scheduler::Scheduler};

pub struct Task<T> {
    result: Buffer<T>,
    thread_id: FiberID,
}

impl<T> Task<T> {
    pub(crate) fn new(thread_id: FiberID) -> Self {
        Self {
            thread_id,
            result: Buffer::default(),
        }
    }

    pub(crate) fn get_ptr<R>(&mut self) -> *mut R {
        self.result.start_offset().cast()
    }

    /// Request cooperative cancellation of this task.
    ///
    /// Delegates directly to the task's `Fiber::cancel()`.
    /// If the fiber is currently sleeping, it is woken up immediately.
    /// Returns `true` if this call newly transitioned the task to cancelled.
    pub fn cancel(&self) -> bool {
        Scheduler::as_static_mut()
            .cancel_fiber_sched(self.thread_id)
            .unwrap()
    }

    /// Check if this task has been requested to cancel.
    pub fn is_cancelled(&self) -> Option<bool> {
        let fiber = Scheduler::as_static_mut().get_at(self.thread_id)?;
        Some(fiber.is_cancelled())
    }

    pub fn await_result(self) -> T {
        let id = Scheduler::current_id().expect("Called outside fiber");
        let sched = Scheduler::as_static_mut();
        let Some(fiber) = sched.get_at_mut(self.thread_id) else {
            panic!("No fiber found");
        };
        fiber.increase_priority();
        sched.join_fiber_sched(id, self.thread_id);

        unsafe { self.result.start_offset().read() }
    }
}

impl Task<()> {
    pub fn await_for(&self) {
        let id = Scheduler::current_id().expect("Called outside fiber");
        let sched = Scheduler::as_static_mut();
        let Some(fiber) = sched.get_at_mut(self.thread_id) else {
            panic!("No fiber found");
        };
        fiber.increase_priority();
        sched.join_fiber_sched(id, self.thread_id);
    }
}
