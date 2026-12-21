use core::{
    cell::{Cell, RefCell, UnsafeCell},
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

use crate::{
    entry::FiberEntry,
    fiber_utils::{FiberID, FiberPriority},
    pq::PriorityQueue,
    scheduler::Scheduler,
};

pub(crate) struct MutexState {
    owner: Cell<Option<FiberID>>,
    recursion: Cell<usize>,
    waiters: RefCell<PriorityQueue<FiberEntry>>,
}

impl MutexState {
    const fn new() -> Self {
        Self {
            owner: Cell::new(None),
            recursion: Cell::new(0),
            waiters: RefCell::new(PriorityQueue::new_gt()),
        }
    }

    /// Updates a suspended waiter's priority in O(log N) and returns the current
    /// owner (if any) so priority inheritance can be propagated.
    pub(crate) fn update_waiter_priority(
        &self,
        fiber_id: FiberID,
        priority: FiberPriority,
    ) -> Option<FiberID> {
        self.waiters.borrow_mut().update_when(
            |entry| entry.get_id() == fiber_id,
            |entry| entry.change_priority(priority),
        );
        self.owner.get()
    }
}

/// A fiber-aware mutex that suspends Suspended fibers cooperatively and resumes
/// them in strict priority order (highest `FiberPriority` first).
pub struct Mutex<T> {
    state: MutexState,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Send for Mutex<T> {}
unsafe impl<T: Send> Sync for Mutex<T> {}

pub struct MutexGuard<'a, T> {
    mutex: &'a Mutex<T>,
}

impl<T> Mutex<T> {
    /// Creates a new mutex protecting `data`.
    pub const fn new(data: T) -> Self {
        Self {
            state: MutexState::new(),
            data: UnsafeCell::new(data),
        }
    }

    /// Acquires the mutex, suspending the calling fiber if the mutex is locked.
    ///
    /// Suspended fibers are stored directly in the mutex's priority queue and woken
    /// up in order of their `FiberPriority`. Re-entrant locking by the same fiber
    /// increments the recursion count without suspending.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        let scheduler = Scheduler::as_static_mut();
        let current_id = scheduler.current_id_sched().expect("Mutex::lock called outside fiber context");

        // Re-entrant lock by the same fiber
        if self.state.owner.get() == Some(current_id) {
            self.state.recursion.set(self.state.recursion.get() + 1);
            return MutexGuard { mutex: self };
        }

        while self.state.owner.get() != Some(current_id) {
            if self.state.owner.get().is_none() {
                self.state.owner.set(Some(current_id));
                self.state.recursion.set(1);
                scheduler.on_mutex_acquired_sched(current_id);
                break;
            }
            let priority = scheduler.priority_of_sched(current_id)
                .expect("Mutex::lock called outside fiber context");
            // Enqueue into mutex priority queue and suspend current fiber
            _ = self
                .state
                .waiters
                .borrow_mut()
                .push(FiberEntry::new(priority, current_id));

            if let Some(owner_id) = self.state.owner.get() {
                scheduler.inherit_priority_sched(owner_id, priority);
            }
            scheduler.set_waiting_mutex_sched(current_id, Some(NonNull::from(&self.state)));
            scheduler.suspend_sched(current_id);
            scheduler.set_waiting_mutex_sched(current_id, None);
        }

        MutexGuard { mutex: self }
    }

    /// Attempts to acquire the mutex without suspending.
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let scheduler = Scheduler::as_static_mut();
        let current_id = scheduler.current_id_sched()?;

        if self.state.owner.get() == Some(current_id) {
            let depth = self.state.recursion.get();
            self.state.recursion.set(depth + 1);
            return Some(MutexGuard { mutex: self });
        }

        if self.state.owner.get().is_none() {
            self.state.owner.set(Some(current_id));
            self.state.recursion.set(1);
            scheduler.on_mutex_acquired_sched(current_id);
            Some(MutexGuard { mutex: self })
        } else {
            None
        }
    }

    fn unlock(&self) {
        let scheduler = Scheduler::as_static_mut();
        let depth = self.state.recursion.get();
        if depth > 1 {
            self.state.recursion.set(depth - 1);
            return;
        }

        let prev_owner = self.state.owner.get();
        self.state.recursion.set(0);
        // Pop the Suspended fiber with the highest priority
        if let Some(waiter) = self.state.waiters.borrow_mut().pop() {
            let waiter_id = waiter.get_id();
            let waiter_priority = waiter.get_priority();
            // Hand over ownership directly to the highest priority waiter
            self.state.owner.set(Some(waiter_id));
            self.state.recursion.set(1);
            if let Some(owner_id) = prev_owner {
                scheduler.on_mutex_released_sched(owner_id);
            }
            scheduler.set_waiting_mutex_sched(waiter_id, None);
            scheduler.on_mutex_acquired_sched(waiter_id);
            scheduler.resume_fiber_sched(waiter_id, waiter_priority);
        } else {
            self.state.owner.set(None);
            if let Some(owner_id) = prev_owner {
                scheduler.on_mutex_released_sched(owner_id);
            }
        }
    }

    /// Returns a mutable reference to the underlying data without locking.
    pub fn get(&self) -> &T {
        unsafe { self.data.as_ref_unchecked() }
    }

    /// Returns a mutable reference to the underlying data without locking.
    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }
}

impl<'a, T> Deref for MutexGuard<'a, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        unsafe { &*self.mutex.data.get() }
    }
}

impl<'a, T> DerefMut for MutexGuard<'a, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.mutex.data.get() }
    }
}

impl<'a, T> Drop for MutexGuard<'a, T> {
    fn drop(&mut self) {
        self.mutex.unlock();
    }
}
