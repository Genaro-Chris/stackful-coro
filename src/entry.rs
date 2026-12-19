use crate::fiber_utils::{FiberID, FiberPriority};

/// An entry in the ready-queue: a fiber id paired with its priority so the
/// max-heap can order fibers without looking up the fiber list.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub(crate)  struct FiberEntry {
    /// Primary sort key — higher priority = popped first.
    priority: FiberPriority,
    /// Fiber index into `Scheduler::fibers`.
    fiber_id: FiberID,
}

impl FiberEntry {
    pub(crate) fn new(priority: FiberPriority, fiber_id: FiberID) -> Self {
        Self { priority, fiber_id }
    }

    pub(crate) fn get_priority(&self) -> FiberPriority {
        self.priority
    }

    pub(crate) fn get_id(&self) -> FiberID {
        self.fiber_id
    }

    pub(crate) fn change_priority(&mut self, priority: FiberPriority) {
        self.priority = priority
    }
}
