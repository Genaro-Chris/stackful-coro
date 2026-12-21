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

    pub(crate) fn get_result(self) -> T {
        unsafe { self.result.start_offset().read() }
    }

    /// Request cooperative cancellation of this task.
    ///
    /// Delegates directly to the task's `Fiber::cancel()`.
    /// If the fiber is currently sleeping, it is woken up immediately.
    /// Returns `true` if this call newly transitioned the task to cancelled.
    pub fn cancel(&self) -> bool {
        let scheduler = Scheduler::as_static_mut();
        scheduler.cancel_fiber_sched(self.thread_id).unwrap()
    }

    /// Check if this task has been requested to cancel.
    pub fn is_cancelled(&self) -> Option<bool> {
        let scheduler = Scheduler::as_static_mut();
        let fiber = scheduler.get_fiber_at_sched(self.thread_id)?;
        Some(fiber.is_cancelled())
    }

    pub fn await_result(self) -> T {
        let scheduler = Scheduler::as_static_mut();
        let id = scheduler.current_id_sched().expect("Called outside fiber");
        let Some(fiber) = scheduler.get_mut_fiber_at_sched(self.thread_id) else {
            panic!("No fiber found");
        };
        if !fiber.is_finished() {
            fiber.increase_priority();
            fiber.wait_for_children(id);
        }
        scheduler.join_fiber_sched(id, self.thread_id);
        unsafe { self.result.start_offset().read() }
    }
}

impl Task<()> {
    pub fn await_for(&self) {
        let scheduler = Scheduler::as_static_mut();
        let id = scheduler.current_id_sched().expect("Called outside fiber");
        let Some(fiber) = scheduler.get_mut_fiber_at_sched(self.thread_id) else {
            panic!("No fiber found");
        };
        if !fiber.is_finished() {
            fiber.increase_priority();
            fiber.wait_for_children(id);
        }
        scheduler.join_fiber_sched(id, self.thread_id);
    }
}
