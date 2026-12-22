use core::cell::UnsafeCell;

use crate::{constlock::ConstLazyLock, scheduler::Scheduler};

struct SchedGlobal(UnsafeCell<Scheduler>);

unsafe impl Sync for SchedGlobal {}
unsafe impl Send for SchedGlobal {}

static SCHEDULER_PTR: ConstLazyLock<SchedGlobal> =
    ConstLazyLock::new(|| SchedGlobal(UnsafeCell::new(Scheduler::new())));

impl Scheduler {
    pub(crate) fn as_static_mut() -> &'static mut Scheduler {
        unsafe { &mut *SCHEDULER_PTR.0.get() }
    }
}
