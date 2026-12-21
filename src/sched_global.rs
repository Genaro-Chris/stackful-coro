use crate::{constlock::ConstLazyLock, scheduler::Scheduler};

static mut SCHEDULER_PTR: ConstLazyLock<Scheduler> = ConstLazyLock::new(Scheduler::new);

impl Scheduler {

    pub(crate) fn as_static_mut() -> &'static mut Scheduler {
        unsafe { &mut *SCHEDULER_PTR }
    }
}
