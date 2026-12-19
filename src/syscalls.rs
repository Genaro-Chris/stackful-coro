use core::arch::asm;

use crate::syscallconstants::SyscallConstants;

#[macro_export]
macro_rules! syscall {
    ($n:expr) => {{ $crate::syscalls::syscall_impl($n, 0, 0, 0, 0, 0, 0) }};
    ($n:expr, $a1:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, 0, 0, 0, 0, 0) }};
    ($n:expr, $a1:expr, $a2:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, $a2, 0, 0, 0, 0) }};
    ($n:expr, $a1:expr, $a2:expr, $a3:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, $a2, $a3, 0, 0, 0) }};
    ($n:expr, $a1:expr, $a2:expr, $a3:expr, $a4:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, $a2, $a3, $a4, 0, 0) }};
    ($n:expr, $a1:expr, $a2:expr, $a3:expr, $a4:expr, $a5:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, $a2, $a3, $a4, $a5, 0) }};
    ($n:expr, $a1:expr, $a2:expr, $a3:expr, $a4:expr, $a5:expr, $a6:expr) => {{ $crate::syscalls::syscall_impl($n, $a1, $a2, $a3, $a4, $a5, $a6) }};
}

// #[inline(always)]
pub(crate) fn syscall_impl(n: SyscallConstants, rdi: i64, rsi: i64, rdx: i64, r10: i64, r8: i64, r9: i64) -> i64 {
    unsafe {
        let ret: i64;
        let syscall_val =  n.bit();
        asm!(
            "syscall",
            in("rax") syscall_val,
            in("rdi") rdi,
            in("rsi") rsi,
            in("rdx") rdx,
            in("r10") r10,
            in("r8") r8,
            in("r9") r9,
            lateout("rax") ret,
            options(nostack, preserves_flags),
            out("rcx") _,
            out("r11") _,
        );
        ret
    }
}
