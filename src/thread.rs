use core::{
    mem::{MaybeUninit, forget, size_of},
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};

use crate::{
    clone::{CloneArgs, CloneFlags, clone3},
    defer,
    fnimpl::FnImpl,
    futex::{FutexFlags, futex_wait_for},
    println,
    stackalloc::StackAllocation,
    syscall,
    syscallconstants::SyscallConstants,
    tls::{tls_destroy, tls_init},
};

const THREAD_STACK_SIZE: usize = 2097152;

struct IDs {
    pidfd: AtomicU32,
    tid: AtomicU32,
    ptid: AtomicU32,
}

impl IDs {
    const fn new() -> Self {
        Self {
            pidfd: AtomicU32::new(0),
            tid: AtomicU32::new(1),
            ptid: AtomicU32::new(0),
        }
    }
}

#[repr(C, align(16))]
struct ThreadStartData<F = fn(())> {
    func: FnImpl<F>,
    detached: NonNull<Thread>,
}

pub struct Thread {
    ids: MaybeUninit<IDs>,
    stack: StackAllocation,
    detached: AtomicBool,
}

unsafe impl Send for Thread {}
unsafe impl Sync for Thread {}

impl Thread {
    pub fn new(f: impl FnOnce() + 'static) -> Self {
        unsafe {
            let stack = StackAllocation::new::<THREAD_STACK_SIZE>();

            if stack.as_ptr().is_null() {
                panic!("Stack cannot be null");
            }
            let ids_ptr = MaybeUninit::new(IDs::new());

            const DATA_SIZE: usize = (size_of::<ThreadStartData>() + 15) & !15;
            let data_ptr = stack.offset(THREAD_STACK_SIZE - DATA_SIZE) as *mut ThreadStartData;

            let child_stack_size = (data_ptr as usize - stack.as_ptr() as usize) as u64;

            let mut thread = Self {
                ids: ids_ptr,
                stack,
                detached: AtomicBool::new(false),
            };

            data_ptr.write(ThreadStartData {
                func: FnImpl::from(move |_: ()| f()),
                detached: NonNull::new_unchecked(&raw mut thread),
            });

            thread.start(data_ptr.cast(), child_stack_size);
            thread
        }
    }

    fn join_thread(&self) {
        if self.detached.load(Ordering::Acquire) {
            return;
        }

        let mut expected = self.get_ids().tid.load(Ordering::Acquire);

        while expected != 0 && !self.detached.load(Ordering::Acquire) {
            futex_wait_for(
                self.get_ids().tid.as_ptr(),
                expected,
                FutexFlags::WAIT_BITSET | FutexFlags::CLOCK_REALTIME,
                FutexFlags::BITSET_MATCH_ANY.bit() as u32,
                Duration::from_millis(1),
            );

            expected = self.get_ids().tid.load(Ordering::Acquire);
        }
    }

    fn start(&mut self, data_ptr: *mut (), child_stack_size: u64) {
        let cl: CloneFlags = CloneFlags::VM
            | CloneFlags::FS
            | CloneFlags::FILES
            | CloneFlags::SIGHAND
            | CloneFlags::THREAD
            | CloneFlags::SYSVSEM
            | CloneFlags::PARENT_SETTID
            | CloneFlags::CHILD_SETTID
            | CloneFlags::PIDFD
            | CloneFlags::CHILD_CLEARTID;

        let ids = self.get_ids();

        let cl_args = CloneArgs {
            flags: cl,
            pidfd: ids.pidfd.as_ptr() as u64,
            // Store TID in the same place for parent and child
            child_tid: ids.tid.as_ptr() as u64,
            parent_tid: ids.ptid.as_ptr() as u64,
            exit_signal: 0,
            stack: self.stack.as_ptr() as u64,
            stack_size: child_stack_size,
            ..Default::default()
        };

        clone3(&cl_args, size_of::<CloneArgs>(), run_thread, data_ptr);
    }

    fn get_ids(&self) -> &IDs {
        unsafe { self.ids.assume_init_ref() }
    }

    pub fn get_is_running(&self) -> bool {
        self.get_ids().tid.load(Ordering::Acquire) != 0
    }

    pub fn get_tid(&self) -> u64 {
        self.get_ids().tid.load(Ordering::Acquire) as u64
    }

    /// Return the OS thread ID (TID) of the calling thread.
    pub fn current_tid() -> u64 {
        syscall!(SyscallConstants::gettid) as _
    }

    /// Cooperatively yield execution of the current thread using only CPU-level
    /// assembly instructions (`pause` on x86, `yield` on ARM) without invoking any syscall.
    #[inline(always)]
    pub fn yield_now() {
        unsafe {
            #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
            core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
            #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
            core::arch::asm!("yield", options(nomem, nostack, preserves_flags));
            #[cfg(target_arch = "riscv64")]
            core::arch::asm!("pause", options(nomem, nostack, preserves_flags));
            #[cfg(not(any(
                target_arch = "x86_64",
                target_arch = "x86",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "riscv64"
            )))]
            core::arch::asm!("", options(nomem, nostack, preserves_flags));
        }
    }

    pub fn join(self) {
        self.join_thread();
    }

    pub fn detach(self) {
        _ = self
            .detached
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed);

        forget(self);
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.join_thread();
    }
}

extern "C" fn run_thread(arg: *mut ()) -> i32 {
    // Set up a fresh TLS block for this child thread.
    tls_init();
    unsafe {
        _ = Thread::set_thread_name("Thread is not a long name at all");
    };

    let _df = defer!(move || {
        tls_destroy();
    });

    unsafe {
        let data_ptr = arg.cast::<ThreadStartData>();
        let data = data_ptr.read();
        let _df = defer!(data.detached; |d| {
            let thread = d.read();
            if thread.detached.load(Ordering::Relaxed) {
                drop(thread);
            }
            println!("After thread func ended");
        });
        data.func.call_func(());
    }

    // Drop all thread-local values and free the TLS block before exit.
    0
}
