use core::ops::{Deref, DerefMut};

use crate::{fiber_utils::FiberID, fibermutex::Mutex, scheduler::Scheduler, vecdeque::VecDeque};

#[derive(Clone, Copy)]
struct TaskLocalEntry<T> {
    fiber_id: FiberID,
    value: T,
}

/// A task-local storage key that scopes values to fibers and their descendants.
///
/// When a fiber registers a value in `TaskLocal`, only that fiber and its child fibers
/// (and subsequent descendants) will see the value. If a child fiber re-registers a value,
/// only that child and its descendants will see the new value; ancestor and sibling fibers
/// will continue to see their existing values.
///
/// Backed by a fiber-aware [`Mutex`] without `std` collections.
pub struct TaskLocal<T> {
    storage: Mutex<VecDeque<TaskLocalEntry<T>>>, // Mutex<[Option<TaskLocalEntry<T>>; 64]>,
}

impl<T> TaskLocal<T> {
    /// Creates a new, empty task-local key.
    pub const fn new() -> Self {
        Self {
            storage: Mutex::new(VecDeque::new()), // Mutex::new([const { None }; 64]),
        }
    }

    /// Register a value for the currently running fiber.
    ///
    /// The current fiber and its descendants (children, grandchildren, etc.) will see this
    /// value. If a child fiber re-registers a new value, only that child and its descendants
    /// will see the updated value.
    ///
    /// Returns the previously registered value for this fiber, if any.
    ///
    /// # Panics
    /// Panics if called outside of a fiber context.
    fn register_at(&self, at: FiberID, value: T) -> Option<T> {
        let mut guard = self.storage.lock();
        let prev = guard
            .pop_back_if(|entry| entry.fiber_id == at)
            .map(|e| e.value);
        _ = guard.push_back(TaskLocalEntry {
            fiber_id: at,
            value,
        });
        prev
    }

    /// Attempts to register a value for the current fiber.
    ///
    /// Returns `Err(value)` if called outside of a fiber context.
    pub fn try_register(&self, value: T) -> Result<Option<T>, T> {
        let scheduler = Scheduler::as_static_mut();
        let Some(current_id) = scheduler.current_id_sched() else {
            return Err(value);
        };
        let Some(mut guard) = self.storage.try_lock() else {
            return Err(value);
        };
        let prev = guard
            .pop_back_if(|e| e.fiber_id == current_id)
            .map(|v| v.value);

        guard.push_back(TaskLocalEntry {
            fiber_id: current_id,
            value,
        });

        Ok(prev)
    }

    /// An alias for [`try_register`].
    pub fn try_set(&self, value: T) -> Result<Option<T>, T> {
        self.try_register(value)
    }

    /// Unregisters the value directly registered by the current fiber, if any.
    ///
    /// After unregistering, the fiber will fall back to seeing any value registered
    /// by an ancestor fiber, or `None` if no ancestor registered a value.
    ///
    /// Returns the unregistered value, or `None` if the current fiber had not
    /// directly registered a value or if called outside a fiber.
    fn unregister_at(&self, id: FiberID) {
        self.storage
            .lock()
            .pop_back_if(|entry| entry.fiber_id == id);
    }

    /// Access the value visible to the current fiber by reference.
    ///
    /// Returns `Some(f(&value))` if a value is visible to the current fiber, or `None`
    /// if no value was registered by this fiber or any of its ancestors (or if called
    /// outside a fiber).
    pub fn with<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&T) -> R,
    {
        let scheduler = Scheduler::as_static_mut();
        let mut fiber_id = scheduler.current_id_sched()?;
        let guard = self.storage.lock();
        loop {
            if let Some(entry) = guard.iter().find(|entry| entry.fiber_id == fiber_id) {
                return Some(f(&entry.value));
            }
            fiber_id = scheduler.task_local_parent_of_sched(fiber_id)?;
        }
    }

    /// Access the value visible to the current fiber by reference.
    ///
    /// Returns `Some(f(&value))` if a value is visible to the current fiber, or `None`
    /// if no value was registered by this fiber or any of its ancestors (or if called
    /// outside a fiber).
    pub fn with_mut<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut T) -> R,
    {
        let scheduler = Scheduler::as_static_mut();
        let mut fiber_id = scheduler.current_id_sched()?;
        let mut guard = self.storage.lock();
        loop {
            if let Some(entry) = guard.iter_mut().find(|entry| entry.fiber_id == fiber_id) {
                return Some(f(&mut entry.value));
            }
            fiber_id = scheduler.task_local_parent_of_sched(fiber_id)?;
        }
    }

    /// Returns `true` if a value is visible to the current fiber.
    pub fn is_set(&self) -> bool {
        let scheduler = Scheduler::as_static_mut();
        let Some(mut fiber_id) = scheduler.current_id_sched() else {
            return false;
        };
        let guard = self.storage.lock();
        loop {
            if guard
                .iter()
                .find(|entry| entry.fiber_id == fiber_id)
                .is_some()
            {
                return true;
            }
            let Some(parent) = scheduler.task_local_parent_of_sched(fiber_id) else {
                return false;
            };
            fiber_id = parent;
        }
    }

    /// Scopes `value` to the execution of `f` for the current fiber.
    ///
    /// When `f` returns, the previous registration state for the current fiber is restored.
    pub fn scope<R>(&self, value: T, f: impl FnOnce() -> R) -> R {
        let scheduler = Scheduler::as_static_mut();
        let current_id =
            scheduler.current_id_sched().expect("TaskLocal::scope called outside fiber context");
        let prev = self.register_at(current_id, value);
        let res = f();
        scheduler.wait_for_children_of_sched(current_id, current_id);
        scheduler.wait_for_task_local_dependents(current_id);
        self.unregister_at(current_id);
        if let Some(prev) = prev {
            self.register_at(current_id, prev);
        }
        res
    }
}

impl<T: Clone> TaskLocal<T> {
    /// Returns a clone of the value visible to the current fiber, or `None` if no value
    /// has been registered for this fiber or its ancestors.
    pub fn get(&self) -> Option<T> {
        self.with(|val| val.clone())
    }

    /// An alias for [`get`].
    pub fn get_cloned(&self) -> Option<T> {
        self.get()
    }

    /// Returns a clone of the value visible to the current fiber, panicking with `msg`
    /// if not set.
    pub fn expect(&self, msg: &str) -> T {
        self.get().expect(msg)
    }

    /// Returns a clone of the value visible to the current fiber, panicking if not set.
    pub fn unwrap(&self) -> T {
        self.get()
            .expect("TaskLocal value not set for current fiber")
    }
}

impl<T> Default for TaskLocal<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Deref for TaskLocal<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        let scheduler = Scheduler::as_static_mut();
        let mut fiber_id =
            scheduler.current_id_sched().expect("TaskLocal::deref called outside fiber context");
        let _guard = self.storage.lock();
        loop {
            if let Some(entry) = self
                .storage
                .get()
                .iter()
                .find(|entry| entry.fiber_id == fiber_id)
            {
                return &entry.value;
            }
            fiber_id = scheduler.task_local_parent_of_sched(fiber_id)
                .expect("TaskLocal value not set for current fiber or ancestors");
        }
    }
}

impl<T> DerefMut for TaskLocal<T> {
    fn deref_mut<'a>(&'a mut self) -> &'a mut Self::Target {
        let scheduler = Scheduler::as_static_mut();
        let mut fiber_id =
            scheduler.current_id_sched().expect("TaskLocal::deref_mut called outside fiber context");
        let my_storage = self.storage.get_mut() as *mut VecDeque<TaskLocalEntry<T>>;
        let _guard = self.storage.lock();
        loop {
            if let Some(entry) = unsafe { &mut *my_storage }
                .iter_mut()
                .find(|entry| entry.fiber_id == fiber_id)
            {
                return &mut entry.value;
            }
            fiber_id = scheduler.task_local_parent_of_sched(fiber_id)
                .expect("TaskLocal value not set for current fiber or ancestors");
        }
    }
}

unsafe impl<T: Send> Send for TaskLocal<T> {}
unsafe impl<T: Send> Sync for TaskLocal<T> {}

#[macro_export]
macro_rules! task_local {
    ($vis:vis static $name:ident : $ty:ty = $init:expr;) => {
        $vis static $name: $crate::tasklocal::TaskLocal<$ty> = $init;
    };
    ($vis:vis static $name:ident : $ty:ty;) => {
        $vis static $name: $crate::tasklocal::TaskLocal<$ty> = $crate::tasklocal::TaskLocal::new();
    };
}
