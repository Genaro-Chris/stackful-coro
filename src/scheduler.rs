use core::{ptr::NonNull, time::Duration};

use crate::{
    context::{Context, MAIN_CTX},
    entry::FiberEntry,
    fiber::Fiber,
    fiber_utils::{FiberID, FiberPriority, FiberState},
    fibermutex::MutexState,
    idlebackend::IdleBackend,
    pq::PriorityQueue,
    println,
    sched_utils::SleepCancellationError,
    sleepentry::SleepEntry,
    task::Task,
    time::{CLOCKFREQ_PER_MICRO_SEC, cycles_to_ns, now},
    timerqueue::TimerQueue,
    vec::Vec,
    yielder::Yielder,
};

pub(crate) struct Scheduler {
    fibers: Vec<Fiber>,
    /// Max-heap ordered by `FiberPriority` — `pop()` always yields the
    /// highest-priority ready fiber.
    ready_queue: PriorityQueue<FiberEntry>,
    sleep_queue: TimerQueue<SleepEntry>,
    current_fiber: Option<FiberID>,
    tsc_ticks_per_us: u64,
    idle_backend: IdleBackend,
    yielder: Yielder,
}

pub(crate) extern "C" fn fiber_trampoline(id: usize) {
    let scheduler = Scheduler::as_static_mut();

    let fid = FiberID::new_without(id);

    {
        let Some(fiber) = scheduler.get_at_mut(fid) else {
            return;
        };
        if fiber.state != FiberState::Running {
            return;
        }
        fiber.execute();
    }
    // Re-fetch the fiber after `execute()` / waiting: they may yield, allowing
    // scheduler operations to mutate/reallocate `fibers`, so the earlier
    // reference must not be carried across those calls.
    if let Some(fiber) = scheduler.get_at_mut(fid) {
        fiber.wait_for_children(fid);
        fiber.finish();
    }
    scheduler.wake_task_local_waiters(fid);
    scheduler.wake_join_waiters(fid);
    scheduler.switch_to_next_or_main(fid);
}

impl Scheduler {
    pub(crate) fn new() -> Self {
        let idle_backend = IdleBackend::detect();
        let tsc_ticks_per_us = *CLOCKFREQ_PER_MICRO_SEC;
        println!(
            "[Scheduler] Backend: {:?} | TSC Rate: {} ticks/us",
            idle_backend, tsc_ticks_per_us
        );

        Self {
            fibers: Vec::new(),
            // Max-heap: highest FiberPriority is popped first.
            ready_queue: PriorityQueue::new_gt(),
            sleep_queue: TimerQueue::new(),
            current_fiber: None,
            tsc_ticks_per_us,
            idle_backend,
            yielder: Yielder::new_locked(),
        }
    }

    pub(crate) fn spawn_child_task<T, F: FnOnce() -> T>(
        &mut self,
        priority: FiberPriority,
        f: F,
    ) -> Task<T> {
        self.spawn_sched_with(self.current_id_sched(), true, true, priority, f)
    }

    pub(crate) fn spawn_task<T, F: FnOnce() -> T>(
        &mut self,
        priority: FiberPriority,
        f: F,
    ) -> Task<T> {
        self.spawn_sched_with(self.current_id_sched(), false, true, priority, f)
    }

    pub(crate) fn spawn_non_child_task<T, F: FnOnce() -> T>(
        &mut self,
        priority: FiberPriority,
        f: F,
    ) -> Task<T> {
        self.spawn_sched_with(self.current_id_sched(), false, false, priority, f)
    }

    pub(crate) fn spawn_child_task_to<T, F: FnOnce() -> T>(
        &mut self,
        parent_id: FiberID,
        priority: FiberPriority,
        f: F,
    ) -> Task<T> {
        let id = FiberID::new();
        let mut task = Task::new(id);

        if let Some(old_fib) = self
            .fibers
            .iter_mut()
            .find(|fib| fib.is_finished())
        {
            old_fib.reset(id, priority, task.get_ptr(), f);
        } else {
            let fiber = Fiber::new(id, priority, task.get_ptr(), f);
            self.fibers.push(fiber);
        }

        self.link_spawned_fiber(parent_id, id, true, true);

        self.ready_queue.push(FiberEntry::new(priority, id));

        task
    }
}

impl Scheduler {
    fn link_spawned_fiber(
        &mut self,
        parent_id: FiberID,
        child_id: FiberID,
        add_child_and_parent: bool,
        add_task_local: bool,
    ) {
        if add_child_and_parent {
            if let Some(current_fib) = self.get_at_mut(parent_id) {
                current_fib.add_child(child_id);
            }
            if let Some(child_fib) = self.get_at_mut(child_id) {
                child_fib.add_parent(parent_id);
            }
        }
        if add_task_local && let Some(child_fib) = self.get_at_mut(child_id) {
            child_fib.add_task_local_parent(parent_id);
        }
    }

    fn spawn_sched_with<T, Func: FnOnce() -> T>(
        &mut self,
        parent_id: Option<FiberID>,
        add_child_and_parent: bool,
        add_task_local: bool,
        priority: FiberPriority,
        f: Func,
    ) -> Task<T> {
        let id = FiberID::new();
        let mut task = Task::new(id);

        if let Some(old_fib) = self
            .fibers
            .iter_mut()
            .find(|fib| fib.is_finished())
        {
            old_fib.reset(id, priority, task.get_ptr(), f);
        } else {
            let fiber = Fiber::new(id, priority, task.get_ptr(), f);
            self.fibers.push(fiber);
        }

        if let Some(current_id) = parent_id {
            self.link_spawned_fiber(current_id, id, add_child_and_parent, add_task_local);
        }

        self.ready_queue.push(FiberEntry::new(priority, id));

        task
    }
}

impl Scheduler {
    #[inline]
    fn switch_to_next_or_main(&mut self, from_id: FiberID) {
        self.wake_expired_sleepers();

        let old_ctx = { &raw mut self.get_at_mut(from_id).expect("current fiber missing").ctx };

        while let Some(entry) = self.ready_queue.pop() {
            let next_id = entry.get_id();
            if next_id == from_id {
                if let Some(fiber) = self.get_at_mut(from_id)
                    && fiber.state == FiberState::Available
                {
                    fiber.state = FiberState::Running;
                    return;
                }
                continue;
            }
            let Some(next_fiber) = self.get_at_mut(next_id) else {
                continue;
            };
            if next_fiber.state != FiberState::Available {
                continue;
            }
            next_fiber.state = FiberState::Running;

            let new_ctx = &raw const next_fiber.ctx;
            self.current_fiber = Some(next_id);
            Context::switch_raw(old_ctx, new_ctx);
            return;
        }

        self.current_fiber = None;
        Context::switch_raw(old_ctx, unsafe { &*MAIN_CTX });
    }

    pub(crate) fn run_sched(&mut self) {
        loop {
            self.wake_expired_sleepers();

            // 2. Run the highest-priority ready fiber
            if let Some(entry) = self.ready_queue.pop() {
                let fid = entry.get_id();
                self.current_fiber = Some(fid);
                let Some(fiber) = self.get_at_mut(fid) else {
                    continue;
                };
                if fiber.state != FiberState::Available {
                    continue;
                }
                fiber.state = FiberState::Running;
                let new_ctx = &raw const fiber.ctx;
                self.current_fiber = Some(fid);
                Context::switch_raw(unsafe { &mut *MAIN_CTX }, new_ctx);
                self.current_fiber = None;
            } else if let Some(next_sleep) = self.sleep_queue.top() {
                // 3. All fibers are asleep! Block in kernel for longer sleeps on Linux,
                // then finish short/remaining waits with the hardware idle backend.
                let wake_tsc = next_sleep.get_wake_tsc();

                const KERNEL_SLEEP_THRESHOLD_NS: u64 = 50_000;
                let remaining_ns = cycles_to_ns(wake_tsc.saturating_sub(now()));
                if remaining_ns > KERNEL_SLEEP_THRESHOLD_NS {
                    next_sleep.lock_for();
                } else {
                    self.idle_backend.sleep_until_tsc(wake_tsc);
                }
            } else if self
                .fibers
                .iter()
                .find(|fib| matches!(fib.state, FiberState::Suspended))
                .is_some()
            {
                self.yielder.lock();
            } else {
                // No ready or sleeping fibers left
                break;
            }
        }
    }
}

impl Scheduler {
    pub(crate) fn yield_from_sched(&mut self, id: FiberID) {
        let Some(fiber) = self.fibers.iter_mut().find(|f| f.id == id) else {
            return;
        };
        fiber.state = FiberState::Available;
        let priority = fiber.priority;
        self.ready_queue.push(FiberEntry::new(priority, id));

        self.switch_to_next_or_main(id);
    }

    pub(crate) fn wake_sleeping_fiber(&mut self, id: FiberID, priority: FiberPriority) {
        self.sleep_queue
            .pop_when(|entry| entry.get_fiber_id() == id)
            .take_if(|entry| {
                if self.yielder.is_locked() {
                    entry.unlock();
                }
                true
            });
        self.ready_queue.push(FiberEntry::new(priority, id));
    }

    pub(crate) fn cancel_fiber_sched(&mut self, id: FiberID) -> Option<bool> {
        Some(self.get_at_mut(id)?.cancel())
    }

    pub(crate) fn is_cancelled_sched(&mut self, id: FiberID) -> Option<bool> {
        Some(self.get_at_mut(id)?.is_cancelled())
    }

    pub(crate) fn suspend_sched(&mut self, id: FiberID) {
        let Some(fiber) = self.get_at_mut(id) else {
            return;
        };
        fiber.state = FiberState::Suspended;
        if self.current_fiber == Some(id) {
            self.switch_to_next_or_main(id);
        }
    }

    pub(crate) fn wait_for_children_of_sched(&mut self, waiter_id: FiberID, parent_id: FiberID) {
        loop {
            let mut next_unfinished = None;
            if let Some(parent) = self.get_at(parent_id) {
                parent.children.iter().for_each(|child_id| {
                    if next_unfinished.is_none()
                        && self.get_at(*child_id).is_some_and(|c| !c.is_finished())
                    {
                        next_unfinished = Some(*child_id);
                    }
                });
            }
            let Some(child_id) = next_unfinished else {
                break;
            };

            self.join_fiber_sched(waiter_id, child_id);
        }
    }

    pub(crate) fn join_fiber_sched(&mut self, waiter_id: FiberID, target_id: FiberID) {
        while self.get_at(target_id).is_some_and(|f| !f.is_finished()) {
            if let Some(target) = self.get_at_mut(target_id) {
                target.add_join_waiter(waiter_id);
            }
            self.suspend_sched(waiter_id);
        }
    }

    fn wake_join_waiters(&mut self, finished_id: FiberID) {
        let mut waiters = Vec::<FiberID>::new();
        if let Some(fiber) = self.get_at_mut(finished_id) {
            fiber.join_waiters.iter().for_each(|wid| {
                waiters.push(*wid);
            });
            fiber.join_waiters.clear();
        }
        waiters.iter().for_each(|wid| {
            if let Some(waiter) = self.get_at(*wid) {
                let priority = waiter.priority;
                self.resume_fiber_sched(*wid, priority);
            }
        });
    }

    pub(crate) fn resume_fiber_sched(&mut self, id: FiberID, priority: FiberPriority) {
        if let Some(fiber) = self.get_at_mut(id)
            && fiber.state == FiberState::Suspended
        {
            fiber.state = FiberState::Available;
            if self.yielder.is_locked() {
                self.yielder.unlock();
            }
            self.ready_queue.push(FiberEntry::new(priority, id));
        }
    }

    pub(crate) fn in_fiber_context(&self) {
        self.current_fiber.expect("Called outside fiber");
    }

    /// Return priority of the given fiber by ID
    pub(crate) fn priority_of_sched(&self, id: FiberID) -> Option<FiberPriority> {
        self.get_at(id).map(|f| f.priority)
    }

    /// Return priority of the given fiber by ID
    pub(crate) fn priority_of_current_sched(&self) -> Option<FiberPriority> {
        let id = self.current_fiber?;
        self.get_at(id).map(|f| f.priority)
    }

    pub(crate) fn current_fiber_sched(&self) -> Option<&Fiber> {
        let id = self.current_fiber?;
        self.get_at(id)
    }

    pub(crate) fn current_mut_fiber_sched(&mut self) -> Option<&mut Fiber> {
        let id = self.current_fiber?;
        self.get_at_mut(id)
    }

    pub(crate) fn get_fiber_at_sched(&self, id: FiberID) -> Option<&Fiber> {
        self.get_at(id)
    }

    pub(crate) fn get_mut_fiber_at_sched(&mut self, id: FiberID) -> Option<&mut Fiber> {
        self.get_at_mut(id)
    }

    pub(crate) fn sleep_for_sched(
        &mut self,
        id: FiberID,
        us: Duration,
    ) -> Result<(), SleepCancellationError> {
        let ticks_per_us = self.tsc_ticks_per_us;
        let Some(fiber) = self.get_at_mut(id) else {
            return Err(SleepCancellationError);
        };
        if fiber.is_cancelled() {
            return Err(SleepCancellationError);
        }

        let nanosecs = us.as_secs() * 1_000_000_000 + us.subsec_nanos() as u64 % 1_000_000_000;
        let delta_ticks = (nanosecs * ticks_per_us) / 1_000;
        let wake_tsc = now().saturating_add(delta_ticks);
        fiber.state = FiberState::Sleeping;
        let entry = SleepEntry::new(wake_tsc, id);
        self.sleep_queue.schedule(wake_tsc, entry);
        self.switch_to_next_or_main(id);
        if self.get_at(id).is_some_and(|fiber| !fiber.is_cancelled()) {
            Ok(())
        } else {
            Err(SleepCancellationError)
        }
    }

    pub(crate) const fn current_id_sched(&self) -> Option<FiberID> {
        self.current_fiber
    }

    #[inline(always)]
    fn get_at(&self, id: FiberID) -> Option<&Fiber> {
        self.fibers.iter().find(|fiber| id == fiber.id)
    }

    #[inline(always)]
    fn get_at_mut(&mut self, id: FiberID) -> Option<&mut Fiber> {
        self.fibers.iter_mut().find(|fiber| id == fiber.id)
    }

    pub(crate) fn task_local_parent_of_sched(&self, id: FiberID) -> Option<FiberID> {
        self.get_at(id).and_then(|f| f.task_local_parent)
    }

    fn has_unfinished_task_local_dependent(&self, root_id: FiberID) -> bool {
        self.fibers
            .iter()
            .find(|fib| {
                if fib.is_finished() {
                    return false;
                }
                let mut cur = fib.task_local_parent;
                while let Some(pid) = cur {
                    if pid == root_id {
                        return true;
                    }
                    cur = self.task_local_parent_of_sched(pid);
                }
                false
            })
            .is_some()
    }

    pub(crate) fn wait_for_task_local_dependents(&mut self, root_id: FiberID) {
        while self.has_unfinished_task_local_dependent(root_id) {
            if let Some(root_fib) = self.get_at_mut(root_id) {
                root_fib.waiting_for_task_locals = true;
            }
            self.suspend_sched(root_id);
        }
    }

    fn wake_task_local_waiters(&mut self, finished_id: FiberID) {
        let mut cur = self.task_local_parent_of_sched(finished_id);
        while let Some(pid) = cur {
            let next = self.task_local_parent_of_sched(pid);
            let should_wake = self
                .get_at(pid)
                .is_some_and(|f| f.waiting_for_task_locals && f.state == FiberState::Suspended)
                && !self.has_unfinished_task_local_dependent(pid);
            if should_wake && let Some(anc) = self.get_at_mut(pid) {
                anc.waiting_for_task_locals = false;
                let priority = anc.priority;
                self.resume_fiber_sched(pid, priority);
            }
            cur = next;
        }
    }

    pub(crate) fn set_waiting_mutex_sched(
        &mut self,
        id: FiberID,
        mutex: Option<NonNull<MutexState>>,
    ) {
        if let Some(fiber) = self.get_at_mut(id) {
            fiber.waiting_mutex = mutex;
        }
    }

    pub(crate) fn on_mutex_acquired_sched(&mut self, id: FiberID) {
        if let Some(fiber) = self.get_at_mut(id) {
            fiber.held_mutex_count += 1;
        }
    }

    pub(crate) fn on_mutex_released_sched(&mut self, id: FiberID) {
        let restored = if let Some(fiber) = self.get_at_mut(id) {
            fiber.held_mutex_count = fiber.held_mutex_count.saturating_sub(1);
            if fiber.held_mutex_count == 0 && fiber.priority != fiber.base_priority {
                fiber.priority = fiber.base_priority;
                Some(fiber.priority)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(base_prio) = restored {
            self.reshuffle_id(id, base_prio);
        }
    }

    pub(crate) fn inherit_priority_sched(&mut self, owner_id: FiberID, inherited: FiberPriority) {
        let boosted = self.get_at_mut(owner_id).is_some_and(|owner| {
            if owner.priority < inherited {
                owner.priority = inherited;
                true
            } else {
                false
            }
        });
        if boosted {
            self.reshuffle_id(owner_id, inherited);
        }
    }

    pub(crate) fn reshuffle_id(&mut self, fiber_id: FiberID, new_priority: FiberPriority) {
        self.ready_queue.update_when(
            |entry| entry.get_id() == fiber_id,
            |entry| entry.change_priority(new_priority),
        );

        let waiting_mutex = self.get_at(fiber_id).and_then(|f| f.waiting_mutex);
        if let Some(mutex_ptr) = waiting_mutex {
            let owner_id =
                unsafe { mutex_ptr.as_ref() }.update_waiter_priority(fiber_id, new_priority);
            if let Some(owner_id) = owner_id {
                self.inherit_priority_sched(owner_id, new_priority);
            }
        }
    }

    pub(crate) fn reshuffle(&mut self, fiber: &Fiber) {
        self.reshuffle_id(fiber.id, fiber.priority);
    }

    #[inline]
    fn wake_expired_sleepers(&mut self) {
        while let Some(entry) = self.sleep_queue.pop_expired() {
            let Some(fiber) = self.get_at_mut(entry.get_fiber_id()) else {
                continue;
            };
            fiber.state = FiberState::Available;
            let ready_entry = FiberEntry::new(fiber.priority, fiber.id);
            self.ready_queue.push(ready_entry);
        }
    }
}

impl Scheduler {}
