use core::{arch::naked_asm, ptr::NonNull};

use crate::{
    context::Context,
    fiber_utils::{FiberID, FiberPriority, FiberState},
    fibermutex::MutexState,
    fnimpl::FnImpl,
    scheduler::{Scheduler, fiber_trampoline},
    stackalloc::StackAllocation,
    vec::Vec,
};

const STACK_SIZE: usize = 4 * 1024 * 1024;

pub(crate) struct Fiber<F = fn(*mut ())> {
    pub(crate) id: FiberID,
    pub(crate) ctx: Context,
    pub(crate) stack: StackAllocation,
    pub(crate) task: FnImpl<F, *mut ()>,
    pub(crate) state: FiberState,
    pub(crate) cancelled: bool,
    pub(crate) base_priority: FiberPriority,
    pub(crate) priority: FiberPriority,
    pub(crate) waiting_mutex: Option<NonNull<MutexState>>,
    pub(crate) held_mutex_count: usize,
    pub(crate) result_ptr: *mut (),
    pub(crate) parent: Option<FiberID>,
    pub(crate) children: Vec<FiberID>,
    pub(crate) task_local_parent: Option<FiberID>,
    pub(crate) waiting_for_task_locals: bool,
    pub(crate) join_waiters: Vec<FiberID>,
}

impl<F: FnOnce(*mut ())> Fiber<F> {
    pub(crate) fn new<T>(
        id: FiberID,
        priority: FiberPriority,
        result_ptr: *mut (),
        f: impl FnOnce() -> T,
    ) -> Self {
        let stack = StackAllocation::new::<STACK_SIZE>();

        Self {
            id,
            ctx: init_stack_ctx(id.id as _, &stack),
            stack,
            task: FnImpl::from(wrap_task(f)),
            state: FiberState::Available,
            cancelled: false,
            base_priority: priority,
            priority,
            waiting_mutex: None,
            held_mutex_count: 0,
            result_ptr,
            children: Vec::new(),
            parent: None,
            task_local_parent: None,
            waiting_for_task_locals: false,
            join_waiters: Vec::new(),
        }
    }

    pub(crate) fn reset<T>(
        &mut self,
        id: FiberID,
        priority: FiberPriority,
        result_ptr: *mut (),
        f: impl FnOnce() -> T,
    ) {
        // (self.stack, self.ctx) = buffer_and_stack::<STACK_SIZE>(self.id.id as u64);
        // Align end of stack to 16-byte boundary while preserving provenance
        // self.stack.reset_range(self.stack.len(), -32);

        self.ctx = init_stack_ctx(id.id as _, &self.stack);
        self.task = FnImpl::from(wrap_task(f));
        self.id = id;
        self.state = FiberState::Available;
        self.cancelled = false;
        self.base_priority = priority;
        self.priority = priority;
        self.waiting_mutex = None;
        self.held_mutex_count = 0;
        self.result_ptr = result_ptr;
        self.parent = None;
        self.children.clear();
        self.task_local_parent = None;
        self.waiting_for_task_locals = false;
        self.join_waiters.clear();
    }

    pub(crate) fn execute(&mut self) {
        let self_ptr: *mut () = (self as *mut Self).cast();
        self.task.call_func(self_ptr);
        // Wait for any child fibers before marking this fiber as Finished so
        // `wake_join_waiters` fires only once all children have completed.
        self.wait_for_children(self.id);
    }
}

impl<F> Fiber<F> {
    pub(crate) fn cancel(&mut self) -> bool {
        let scheduler = Scheduler::as_static_mut();
        let was_cancelled = self.cancelled;
        self.cancelled = true;
        if self.state == FiberState::Sleeping {
            self.state = FiberState::Available;
            scheduler.wake_sleeping_fiber(self.id, self.priority);
        }
        self.apply_to_children_of(|child| {
            child.cancel();
        });
        !was_cancelled
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub(crate) fn finish(&mut self) {
        if self.state == FiberState::Finished {
            return;
        }
        self.state = FiberState::Finished;
        if self.children_finished() {
            self.children.clear();
        }
    }

    #[inline]
    fn children_finished(&self) -> bool {
        let sched = Scheduler::as_static_mut();
        self.children.iter().all(|child_id| {
            sched
                .get_fiber_at_sched(*child_id)
                .is_none_or(|child| child.is_finished())
        })
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.state == FiberState::Finished && self.children_finished()
    }

    pub(crate) fn increase_priority(&mut self) {
        let scheduler = Scheduler::as_static_mut();
        if self.priority < FiberPriority::HIGH {
            self.priority = FiberPriority::HIGH;
        }
        scheduler.reshuffle_id(self.id, self.priority);
        self.apply_to_children_of(|child| {
            child.increase_priority();
        });
    }

    pub(crate) fn add_child(&mut self, id: FiberID) {
        self.children.push(id);
        if self.cancelled
            && let Some(child) = Scheduler::as_static_mut().get_mut_fiber_at_sched(id)
        {
            child.cancel();
        }
    }

    pub(crate) fn add_parent(&mut self, id: FiberID) {
        self.parent.replace(id);
        if !self.cancelled
            && let Some(parent) = Scheduler::as_static_mut().get_fiber_at_sched(id)
            && parent.is_cancelled()
        {
            self.cancel();
        }
    }

    pub(crate) fn add_task_local_parent(&mut self, id: FiberID) {
        self.task_local_parent.replace(id);
    }

    pub(crate) fn add_join_waiter(&mut self, id: FiberID) {
        if self.join_waiters.iter().position(|w| *w == id).is_none() {
            self.join_waiters.push(id);
        }
    }

    pub(crate) fn wait_for_children(&self, waiter_id: FiberID) {
        let scheduler = Scheduler::as_static_mut();
        loop {
            let mut next_unfinished = None;
            if let Some(parent) = scheduler.get_fiber_at_sched(waiter_id) {
                parent.children.iter().for_each(|child_id| {
                    if next_unfinished.is_none()
                        && scheduler.get_fiber_at_sched(*child_id).is_some_and(|c| !c.is_finished())
                    {
                        next_unfinished = Some(*child_id);
                    }
                });
            }
            let Some(child_id) = next_unfinished else {
                break;
            };

            scheduler.join_fiber_sched(waiter_id, child_id);
        }
    }

    pub(crate) fn apply_to_children_of(&mut self, func: impl Fn(&mut Fiber)) {
        let scheduler = Scheduler::as_static_mut();
        for i in 0..self.children.len() {
            let child_id = self.children[i];
            let Some(child) = scheduler.get_mut_fiber_at_sched(child_id) else {
                continue;
            };
            func(child);
        }
    }
}

#[unsafe(naked)]
extern "C" fn skip() {
    naked_asm!("ud2"); // Trap if a fiber ever returns past `call`
}

#[inline]
fn wrap_task<T>(f: impl FnOnce() -> T) -> impl FnOnce(*mut ()) {
    move |raw_ptr| {
        let fiber = unsafe { &mut *raw_ptr.cast::<Fiber>() };
        let result = f();
        unsafe {
            if !fiber.result_ptr.is_null() {
                fiber.result_ptr.cast::<T>().write(result);
            }
        }
    }
}

fn init_stack_ctx(thread_ptr: u64, stack: &StackAllocation) -> Context {
    // Align end of stack to 16-byte boundary while preserving provenance
    let s_ptr = stack.end_offset().map_addr(|addr| addr & !15);

    Context::prepare_stack(thread_ptr, s_ptr, fiber_trampoline, skip)
}
