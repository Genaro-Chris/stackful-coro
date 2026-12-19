use crate::{constlock::ConstLazyLock, scheduler::Scheduler};

static mut SCHEDULER_PTR: ConstLazyLock<Scheduler> = ConstLazyLock::new(Scheduler::new);

impl Scheduler {

    pub(crate) fn as_static_mut() -> &'static mut Scheduler {
        unsafe { (&raw mut SCHEDULER_PTR).as_mut_unchecked() }
    }
}
