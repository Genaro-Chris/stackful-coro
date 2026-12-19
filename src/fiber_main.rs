use core::mem::MaybeUninit;

use crate::{defer, fiber_utils::FiberPriority, scheduler::Scheduler, task::Task};

pub fn fiber_main<T: 'static>(func: impl FnOnce() -> T + 'static) -> T {
    unsafe {
        let mut result: MaybeUninit<Task<T>> = MaybeUninit::uninit();

        {
            let _df = defer!(|| {
                Scheduler::run();
            });

            let spawn_task = Scheduler::spawn(FiberPriority::BACKGROUND, move || func())
                .expect("Something bad happened");

            result.write(spawn_task);
        }

        result.assume_init().get_ptr::<T>().read()
    }
}
