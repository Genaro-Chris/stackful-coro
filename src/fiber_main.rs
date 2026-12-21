use crate::{defer, fiber_utils::FiberPriority, scheduler::Scheduler, task::Task};

pub fn fiber_main<T: 'static>(func: impl FnOnce() -> T + 'static) -> T {
    let task: Task<T>;

    {
        let _df = defer!(|| {
            Scheduler::run();
        });

        task = Scheduler::spawn(FiberPriority::BACKGROUND, move || func());
    }

    task.get_result()
}
