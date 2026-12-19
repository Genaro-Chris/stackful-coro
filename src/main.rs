#![feature(linkage)]
//
#![feature(lang_items)]
#![no_std]
#![no_main]
#![allow(dead_code)]

mod allocate;
mod allocator;
mod buffer;
mod calibrate;
mod clone;
mod constlock;
mod cont_utils;
mod context;
mod continuation;
mod defer;
mod entry;
mod fiber;
mod fiber_main;
mod fiber_nursery;
mod fiber_utils;
mod fibermutex;
mod fnimpl;
mod futex;
mod idlebackend;
mod mem;
mod pq;
mod print_utils;
mod queue;
mod sched_global;
mod sched_utils;
mod scheduler;
mod sleep;
mod sleepentry;
mod stack_box;
mod stackalloc;
mod stream;
mod syscallconstants;
mod syscalls;
mod task;
mod tasklocal;
mod thread;
mod thread_utils;
mod time;
mod timerqueue;
mod tls;
mod utils;
mod vec;
mod vecdeque;
mod yielder;

use core::time::Duration;

use crate::{fiber_utils::FiberPriority, fiber_main::fiber_main, scheduler::Scheduler};

task_local! {
    static MY_VALUE: u32;
}

pub(crate) fn entry(_: usize, _: *const *mut u8, _: *const *mut u8) -> usize {
    fiber_main(|| {
        let Some(main_fiber) = Scheduler::current_fiber() else {
            return;
        };
        println!("[First Main fiber {:?}]", main_fiber.id);
        MY_VALUE.scope(99, || {
            assert_eq!(*MY_VALUE, 99);
            println!("Asserted in scope");
            Scheduler::spawn(FiberPriority::UTILITY, || {
                assert_eq!(*MY_VALUE, 99);
                println!("Assert inside scope");

                if let Some(task) = Scheduler::spawn(FiberPriority::LOW, || 999) {
                    println!("First task got {}", task.await_result());
                }

                Scheduler::spawn(FiberPriority::MEDIUM, || {
                    let Some(fiber) = Scheduler::current_fiber() else {
                        return;
                    };

                    for i in 1..=3 {
                        println!("[{:?}] Tick {} -> sleeping 2s", fiber.id, i);
                        Scheduler::sleep_for(Duration::from_secs(2));
                        println!("[{:?}] Tick {} done sleeping for 2s", fiber.id, i);
                    }
                    println!("[{:?}] Done!", fiber.id);
                });

                Scheduler::spawn(FiberPriority::HIGH, || {
                    let Some(fiber) = Scheduler::current_fiber() else {
                        return;
                    };
                    println!("Before change {}", *MY_VALUE);

                    for i in 1..=5 {
                        println!("[{:?}] Fast tick {} -> sleeping 1s", fiber.id, i);
                        Scheduler::sleep_for(Duration::from_secs(1));
                        println!("[{:?}] Tick {} done sleeping for 1s", fiber.id, i);
                    }
                    println!("[{:?}] Done!", fiber.id);
                });

                Scheduler::yield_now();

                let Some(task) = Scheduler::spawn(FiberPriority::LOW, || {
                    let Some(fiber) = Scheduler::current_fiber() else {
                        panic!("no fiber");
                    };
                    println!("Last [{:?}] sleeping for 1s", fiber.id);
                    Scheduler::sleep_for(Duration::from_secs(1));
                    println!("Last [{:?}] done sleeping for 1s", fiber.id);
                    println!("Last [{:?}] result {}", fiber.id, 678);
                    678
                }) else {
                    return;
                };
                let res = task.await_result();
                println!("[Main fiber {:?}] got {res}", main_fiber.id);
            });
        });
    });
    0
}
