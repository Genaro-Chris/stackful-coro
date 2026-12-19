use core::{
    arch::{asm, naked_asm},
    ops::BitOr,
};

#[derive(Default)]
#[repr(transparent)]
pub(crate) struct CloneFlags(u64);

impl CloneFlags {
    pub const CSIGNAL: Self = Self(0x0000_00ff);
    pub const NEWTIME: Self = Self(0x0000_0080);
    pub const VM: Self = Self(0x0000_0100);
    pub const FS: Self = Self(0x0000_0200);
    pub const FILES: Self = Self(0x0000_0400);
    pub const SIGHAND: Self = Self(0x0000_0800);
    pub const PIDFD: Self = Self(0x0000_1000);
    pub const PTRACE: Self = Self(0x0000_2000);
    pub const VFORK: Self = Self(0x0000_4000);
    pub const PARENT: Self = Self(0x0000_8000);
    pub const THREAD: Self = Self(0x0001_0000);
    pub const NEWNS: Self = Self(0x0002_0000);
    pub const SYSVSEM: Self = Self(0x0004_0000);
    pub const SETTLS: Self = Self(0x0008_0000);
    pub const PARENT_SETTID: Self = Self(0x0010_0000);
    pub const CHILD_CLEARTID: Self = Self(0x0020_0000);
    pub const DETACHED: Self = Self(0x0040_0000);
    pub const UNTRACED: Self = Self(0x0080_0000);
    pub const CHILD_SETTID: Self = Self(0x0100_0000);
    pub const NEWCGROUP: Self = Self(0x0200_0000);
    pub const NEWUTS: Self = Self(0x0400_0000);
    pub const NEWIPC: Self = Self(0x0800_0000);
    pub const NEWUSER: Self = Self(0x1000_0000);
    pub const NEWPID: Self = Self(0x2000_0000);
    pub const NEWNET: Self = Self(0x4000_0000);
    pub const IO: Self = Self(0x8000_0000);

    pub const fn bits(self) -> u64 {
        self.0
    }
}

impl BitOr for CloneFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

#[derive(Default)]
#[repr(C)]
pub(crate) struct CloneArgs {
    pub(crate) flags: CloneFlags, // Flags bit mask
    pub(crate) pidfd: u64,        // Where to store PID file descriptor (int *)
    pub(crate) child_tid: u64,    // Where to store child TID, in child's memory (pid_t *)
    pub(crate) parent_tid: u64,   // Where to store child TID, in parent's memory (pid_t *)
    pub(crate) exit_signal: u64,  // Signal to deliver to parent on child termination
    pub(crate) stack: u64,        // Pointer to lowest byte of stack
    pub(crate) stack_size: u64,   // Size of stack
    pub(crate) tls: u64,          // Location of new TLS
    pub(crate) set_tid: u64,      // Pointer to a pid_t array (since Linux 5.5)
    pub(crate) set_tid_size: u64, // Number of elements in set_tid (since Linux 5.5)
    pub(crate) cgroup: u64,       // File descriptor for target cgroup of child (since Linux 5.7)
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn thread_start() -> ! {
    naked_asm!(
        "xor ebp, ebp",
        "and rsp, -16",
        "mov rdi, r8",
        "call r9",
        "mov rdi, rax",
        "mov rax, 60",
        "syscall",
        "ud2",
    );
}

pub(crate) fn clone3(
    args: *const CloneArgs,
    size_: usize,
    entry: extern "C" fn(*mut ()) -> i32,
    raw_ptr: *mut (),
) -> u64 {
    let res: u64;
    unsafe {
        asm!(
            "mov rax, 435",
            "syscall",
            "test rax, rax",
            "jz thread_start",
            in("rdi") args,
            in("rsi") size_,
            in("r8") raw_ptr,
            in("r9") entry,
            lateout("rax") res,
            out("rcx") _,
            out("r11") _,
            options(nostack)
        );
    }
    res
}
