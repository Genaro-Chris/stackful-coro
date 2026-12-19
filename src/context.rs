use core::arch::naked_asm;

use crate::constlock::ConstLazyLock;

pub(crate) static mut MAIN_CTX: ConstLazyLock<Context> = ConstLazyLock::new(Context::default);

/// Callee-saved CPU context for System V x86-64 ABI (`no_std`, unprivileged
/// and bare-metal compatible).
#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
#[repr(C, align(64))]
#[derive(Default)]
pub(crate) struct Context {
    rsp: u64,
    r15: u64,
    r14: u64,
    r13: u64,
    r12: u64,
    rbx: u64,
    rbp: u64,
    thread_ptr: u64,
}

/// Callee-saved CPU context for Win64 / Microsoft x64 ABI (Windows & UEFI, `no_std`).
#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
#[repr(C, align(16))]
#[derive(Default)]
pub(crate) struct Context {
    rsp: u64,
    rip: u64,
    rbx: u64,
    rbp: u64,
    rdi: u64,
    rsi: u64,
    r12: u64,
    r13: u64,
    r14: u64,
    r15: u64,
    thread_ptr: u64,
    _pad: u64,
    #[cfg(target_feature = "sse")]
    xmm: [u128; 10],
}

/// Callee-saved CPU context for AAPCS64 (ARM64), unprivileged and bare-metal `no_std`.
#[cfg(target_arch = "aarch64")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct Context {
    sp: u64,
    lr: u64,
    x19: u64,
    x20: u64,
    x21: u64,
    x22: u64,
    x23: u64,
    x24: u64,
    x25: u64,
    x26: u64,
    x27: u64,
    x28: u64,
    x29: u64,
    thread_ptr: u64,
    #[cfg(target_feature = "fp-armv8")]
    d: [u64; 8],
}

/// Callee-saved CPU context for AAPCS32 (32-bit ARM & Cortex-M Thumb), unprivileged
/// and bare-metal `no_std`.
#[cfg(target_arch = "arm")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct Context {
    sp: u32,
    lr: u32,
    r4: u32,
    r5: u32,
    r6: u32,
    r7: u32,
    r8: u32,
    r9: u32,
    r10: u32,
    r11: u32,
    thread_ptr: u32,
    #[cfg(all(
        target_abi = "eabihf",
        any(
            target_feature = "fpregs",
            target_feature = "vfp2sp",
            target_feature = "vfp2"
        )
    ))]
    s: [u32; 16],
}

/// Callee-saved CPU context for RISC-V (RV32 / RV64), unprivileged and bare-metal `no_std`.
#[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
#[repr(C)]
#[derive(Default)]
pub(crate) struct Context {
    sp: usize,
    ra: usize,
    s0: usize,
    s1: usize,
    thread_ptr: usize,
    #[cfg(target_arch = "riscv32")]
    _pad: u32,
    #[cfg(not(target_feature = "e"))]
    s2_to_s11: [usize; 10],
    #[cfg(target_feature = "d")]
    fs: [u64; 12],
    #[cfg(all(target_feature = "f", not(target_feature = "d")))]
    fs: [u32; 12],
}

#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
const _: () = {
    assert!(core::mem::size_of::<Context>() == 64);
    assert!(core::mem::offset_of!(Context, rsp) == 0x00);
    assert!(core::mem::offset_of!(Context, r15) == 0x08);
    assert!(core::mem::offset_of!(Context, r14) == 0x10);
    assert!(core::mem::offset_of!(Context, r13) == 0x18);
    assert!(core::mem::offset_of!(Context, r12) == 0x20);
    assert!(core::mem::offset_of!(Context, rbx) == 0x28);
    assert!(core::mem::offset_of!(Context, rbp) == 0x30);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x38);
};

#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
const _: () = {
    assert!(core::mem::offset_of!(Context, rsp) == 0x00);
    assert!(core::mem::offset_of!(Context, rip) == 0x08);
    assert!(core::mem::offset_of!(Context, rbx) == 0x10);
    assert!(core::mem::offset_of!(Context, rbp) == 0x18);
    assert!(core::mem::offset_of!(Context, rdi) == 0x20);
    assert!(core::mem::offset_of!(Context, rsi) == 0x28);
    assert!(core::mem::offset_of!(Context, r12) == 0x30);
    assert!(core::mem::offset_of!(Context, r13) == 0x38);
    assert!(core::mem::offset_of!(Context, r14) == 0x40);
    assert!(core::mem::offset_of!(Context, r15) == 0x48);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x50);
    #[cfg(target_feature = "sse")]
    assert!(core::mem::offset_of!(Context, xmm) == 0x60);
};

#[cfg(target_arch = "aarch64")]
const _: () = {
    assert!(core::mem::offset_of!(Context, sp) == 0x00);
    assert!(core::mem::offset_of!(Context, lr) == 0x08);
    assert!(core::mem::offset_of!(Context, x19) == 0x10);
    assert!(core::mem::offset_of!(Context, x29) == 0x60);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x68);
    #[cfg(target_feature = "fp-armv8")]
    assert!(core::mem::offset_of!(Context, d) == 0x70);
};

#[cfg(target_arch = "arm")]
const _: () = {
    assert!(core::mem::offset_of!(Context, sp) == 0x00);
    assert!(core::mem::offset_of!(Context, lr) == 0x04);
    assert!(core::mem::offset_of!(Context, r4) == 0x08);
    assert!(core::mem::offset_of!(Context, r11) == 0x24);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x28);
    #[cfg(all(
        target_abi = "eabihf",
        any(
            target_feature = "fpregs",
            target_feature = "vfp2sp",
            target_feature = "vfp2"
        )
    ))]
    assert!(core::mem::offset_of!(Context, s) == 0x2c);
};

#[cfg(target_arch = "riscv64")]
const _: () = {
    assert!(core::mem::offset_of!(Context, sp) == 0x00);
    assert!(core::mem::offset_of!(Context, ra) == 0x08);
    assert!(core::mem::offset_of!(Context, s0) == 0x10);
    assert!(core::mem::offset_of!(Context, s1) == 0x18);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x20);
    #[cfg(not(target_feature = "e"))]
    assert!(core::mem::offset_of!(Context, s2_to_s11) == 0x28);
    #[cfg(any(target_feature = "d", target_feature = "f"))]
    assert!(core::mem::offset_of!(Context, fs) == 0x78);
};

#[cfg(target_arch = "riscv32")]
const _: () = {
    assert!(core::mem::offset_of!(Context, sp) == 0x00);
    assert!(core::mem::offset_of!(Context, ra) == 0x04);
    assert!(core::mem::offset_of!(Context, s0) == 0x08);
    assert!(core::mem::offset_of!(Context, s1) == 0x0c);
    assert!(core::mem::offset_of!(Context, thread_ptr) == 0x10);
    #[cfg(not(target_feature = "e"))]
    assert!(core::mem::offset_of!(Context, s2_to_s11) == 0x18);
    #[cfg(all(
        not(target_feature = "e"),
        any(target_feature = "d", target_feature = "f")
    ))]
    assert!(core::mem::offset_of!(Context, fs) == 0x40);
};

impl Context {
    pub(crate) fn new(thread_ptr: u64, rsp: u64) -> Self {
        #[cfg(all(
            target_arch = "x86_64",
            not(any(target_os = "windows", target_os = "uefi"))
        ))]
        {
            Context {
                rsp,
                thread_ptr,
                ..Default::default()
            }
        }

        #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
        {
            Context {
                rsp,
                rip: bootstrap_trampoline as *const () as usize as u64,
                thread_ptr,
                ..Default::default()
            }
        }

        #[cfg(target_arch = "aarch64")]
        {
            Context {
                sp: rsp,
                lr: bootstrap_trampoline as *const () as usize as u64,
                thread_ptr,
                ..Default::default()
            }
        }

        #[cfg(target_arch = "arm")]
        {
            Context {
                sp: rsp as u32,
                lr: bootstrap_trampoline as *const () as usize as u32,
                thread_ptr: thread_ptr as u32,
                ..Default::default()
            }
        }

        #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
        {
            Context {
                sp: rsp as usize,
                ra: bootstrap_trampoline as *const () as usize,
                thread_ptr: thread_ptr as usize,
                ..Default::default()
            }
        }
    }

    /// Initializes the top of an allocated stack buffer with `(entry, guard)` and
    /// returns the aligned initial stack pointer preserving strict provenance rules.
    ///
    /// # Safety
    /// `stack_end` must point to the exclusive end of a writable, at least 64-byte stack buffer.
    #[inline]
    pub(crate) fn prepare_stack(thread_ptr: u64, stack_end: *mut u8, entry: extern "C" fn(usize), guard: extern "C" fn()) -> Self {
        let s_ptr = stack_end.map_addr(|addr| addr & !15);
        unsafe {
            s_ptr.sub(24).cast::<usize>().write(guard as *const () as usize);
            s_ptr.sub(32).cast::<usize>().write(entry as *const () as usize);
            Context::new(thread_ptr, s_ptr.sub(32).addr() as u64)
        }
    }

    /// Switches directly between two context pointers without holding Rust `&mut`
    /// references across the stack swap.
    ///
    /// # Safety
    /// Both `old` and `new` must point to valid, non-aliasing `Context` instances that
    /// remain pinned in memory for the duration of the suspension.
    #[inline(always)]
    pub(crate) fn switch_raw(old: *mut Self, new: *const Self) {
        unsafe {
            switch_context(old, new);
        }
    }
}

/// First-switch stack trampoline on Win64: converts the `[rsp + 0]` entry / `[rsp + 8]`
/// guard layout into Microsoft x64 entry alignment (`rsp % 16 == 8`) with 32 bytes of valid
/// shadow space inside the allocated stack buffer, preserving `rcx` (`thread_ptr`).
#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
#[unsafe(naked)]
unsafe extern "C" fn bootstrap_trampoline() {
    naked_asm!(
        "mov rax, [rsp]",
        "mov r10, [rsp + 8]",
        "sub rsp, 8",
        "mov [rsp], r10",
        "jmp rax",
    );
}

/// First-switch stack trampoline on link-register architectures (ARM, ARM64, RISC-V).
/// Reads `(entry, return_guard)` from `[sp + 0]` and `[sp + 8]`, restores 16-byte stack
/// alignment, preserves `arg0` (`thread_ptr`), and tail-jumps to `entry`.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bootstrap_trampoline() {
    naked_asm!("ldp x16, x30, [sp], #32", "br x16",);
}

#[cfg(target_arch = "arm")]
#[unsafe(naked)]
unsafe extern "C" fn bootstrap_trampoline() {
    naked_asm!(
        "ldr r2, [sp, #0]",
        "ldr r3, [sp, #8]",
        "mov lr, r3",
        "add sp, sp, #32",
        "bx r2",
    );
}

#[cfg(target_arch = "riscv64")]
#[unsafe(naked)]
unsafe extern "C" fn bootstrap_trampoline() {
    naked_asm!("ld t0, 0(sp)", "ld ra, 8(sp)", "addi sp, sp, 32", "jr t0",);
}

#[cfg(target_arch = "riscv32")]
#[unsafe(naked)]
unsafe extern "C" fn bootstrap_trampoline() {
    naked_asm!("lw t0, 0(sp)", "lw ra, 8(sp)", "addi sp, sp, 32", "jr t0",);
}

#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
#[unsafe(naked)]
unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
    naked_asm!(
        "mov [rdi + 0x00], rsp",
        "mov [rdi + 0x08], r15",
        "mov [rdi + 0x10], r14",
        "mov [rdi + 0x18], r13",
        "mov [rdi + 0x20], r12",
        "mov [rdi + 0x28], rbx",
        "mov [rdi + 0x30], rbp",
        "mov rsp, [rsi + 0x00]",
        "mov r15, [rsi + 0x08]",
        "mov r14, [rsi + 0x10]",
        "mov r13, [rsi + 0x18]",
        "mov r12, [rsi + 0x20]",
        "mov rbx, [rsi + 0x28]",
        "mov rbp, [rsi + 0x30]",
        "mov rdi, [rsi + 0x38]",
        "pop rax",
        "jmp rax",
        "ud2"
    );
}

#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
macro_rules! def_win64_switch {
    ([$($fp_save:literal),* $(,)?], [$($fp_restore:literal),* $(,)?]) => {
        #[unsafe(naked)]
        unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
            naked_asm!(
                "pop rax",
                "mov [rcx + 0x00], rsp",
                "mov [rcx + 0x08], rax",
                "mov [rcx + 0x10], rbx",
                "mov [rcx + 0x18], rbp",
                "mov [rcx + 0x20], rdi",
                "mov [rcx + 0x28], rsi",
                "mov [rcx + 0x30], r12",
                "mov [rcx + 0x38], r13",
                "mov [rcx + 0x40], r14",
                "mov [rcx + 0x48], r15",
                $($fp_save,)*
                "mov rsp, [rdx + 0x00]",
                "mov rax, [rdx + 0x08]",
                "mov rbx, [rdx + 0x10]",
                "mov rbp, [rdx + 0x18]",
                "mov rdi, [rdx + 0x20]",
                "mov rsi, [rdx + 0x28]",
                "mov r12, [rdx + 0x30]",
                "mov r13, [rdx + 0x38]",
                "mov r14, [rdx + 0x40]",
                "mov r15, [rdx + 0x48]",
                $($fp_restore,)*
                "mov rcx, [rdx + 0x50]",
                "jmp rax",
            );
        }
    };
}

#[cfg(all(
    target_arch = "x86_64",
    any(target_os = "windows", target_os = "uefi"),
    target_feature = "sse"
))]
def_win64_switch!(
    [
        "movups [rcx + 0x60], xmm6",
        "movups [rcx + 0x70], xmm7",
        "movups [rcx + 0x80], xmm8",
        "movups [rcx + 0x90], xmm9",
        "movups [rcx + 0xa0], xmm10",
        "movups [rcx + 0xb0], xmm11",
        "movups [rcx + 0xc0], xmm12",
        "movups [rcx + 0xd0], xmm13",
        "movups [rcx + 0xe0], xmm14",
        "movups [rcx + 0xf0], xmm15",
    ],
    [
        "movups xmm6, [rdx + 0x60]",
        "movups xmm7, [rdx + 0x70]",
        "movups xmm8, [rdx + 0x80]",
        "movups xmm9, [rdx + 0x90]",
        "movups xmm10, [rdx + 0xa0]",
        "movups xmm11, [rdx + 0xb0]",
        "movups xmm12, [rdx + 0xc0]",
        "movups xmm13, [rdx + 0xd0]",
        "movups xmm14, [rdx + 0xe0]",
        "movups xmm15, [rdx + 0xf0]",
    ]
);

#[cfg(all(
    target_arch = "x86_64",
    any(target_os = "windows", target_os = "uefi"),
    not(target_feature = "sse")
))]
def_win64_switch!([], []);

#[cfg(target_arch = "aarch64")]
macro_rules! def_aarch64_switch {
    ([$($fp_save:literal),* $(,)?], [$($fp_restore:literal),* $(,)?]) => {
        #[unsafe(naked)]
        unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
            naked_asm!(
                "mov x9, sp",
                "stp x9, x30, [x0, #0x00]",
                "stp x19, x20, [x0, #0x10]",
                "stp x21, x22, [x0, #0x20]",
                "stp x23, x24, [x0, #0x30]",
                "stp x25, x26, [x0, #0x40]",
                "stp x27, x28, [x0, #0x50]",
                "str x29, [x0, #0x60]",
                $($fp_save,)*
                "ldp x9, x30, [x1, #0x00]",
                "mov sp, x9",
                "ldp x19, x20, [x1, #0x10]",
                "ldp x21, x22, [x1, #0x20]",
                "ldp x23, x24, [x1, #0x30]",
                "ldp x25, x26, [x1, #0x40]",
                "ldp x27, x28, [x1, #0x50]",
                "ldr x29, [x1, #0x60]",
                $($fp_restore,)*
                "ldr x0, [x1, #0x68]",
                "ret",
            );
        }
    };
}

#[cfg(all(target_arch = "aarch64", target_feature = "fp-armv8"))]
def_aarch64_switch!(
    [
        "stp d8, d9, [x0, #0x70]",
        "stp d10, d11, [x0, #0x80]",
        "stp d12, d13, [x0, #0x90]",
        "stp d14, d15, [x0, #0xa0]",
    ],
    [
        "ldp d8, d9, [x1, #0x70]",
        "ldp d10, d11, [x1, #0x80]",
        "ldp d12, d13, [x1, #0x90]",
        "ldp d14, d15, [x1, #0xa0]",
    ]
);

#[cfg(all(target_arch = "aarch64", not(target_feature = "fp-armv8")))]
def_aarch64_switch!([], []);

#[cfg(target_arch = "arm")]
macro_rules! def_arm_switch {
    ([$($fp_save:literal),* $(,)?], [$($fp_restore:literal),* $(,)?]) => {
        #[unsafe(naked)]
        unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
            naked_asm!(
                "mov r2, sp",
                "str r2, [r0, #0x00]",
                "mov r2, lr",
                "str r2, [r0, #0x04]",
                "str r4, [r0, #0x08]",
                "str r5, [r0, #0x0c]",
                "str r6, [r0, #0x10]",
                "str r7, [r0, #0x14]",
                "mov r2, r8",
                "str r2, [r0, #0x18]",
                "mov r2, r9",
                "str r2, [r0, #0x1c]",
                "mov r2, r10",
                "str r2, [r0, #0x20]",
                "mov r2, r11",
                "str r2, [r0, #0x24]",
                $($fp_save,)*
                "ldr r2, [r1, #0x00]",
                "mov sp, r2",
                "ldr r2, [r1, #0x04]",
                "mov lr, r2",
                "ldr r4, [r1, #0x08]",
                "ldr r5, [r1, #0x0c]",
                "ldr r6, [r1, #0x10]",
                "ldr r7, [r1, #0x14]",
                "ldr r2, [r1, #0x18]",
                "mov r8, r2",
                "ldr r2, [r1, #0x1c]",
                "mov r9, r2",
                "ldr r2, [r1, #0x20]",
                "mov r10, r2",
                "ldr r2, [r1, #0x24]",
                "mov r11, r2",
                $($fp_restore,)*
                "ldr r0, [r1, #0x28]",
                "bx lr",
            );
        }
    };
}

#[cfg(all(
    target_arch = "arm",
    target_abi = "eabihf",
    any(
        target_feature = "fpregs",
        target_feature = "vfp2sp",
        target_feature = "vfp2"
    )
))]
def_arm_switch!(
    ["add r2, r0, #0x2c", "vstmia r2, {{s16-s31}}"],
    ["add r2, r1, #0x2c", "vldmia r2, {{s16-s31}}"]
);

#[cfg(all(
    target_arch = "arm",
    not(all(
        target_abi = "eabihf",
        any(
            target_feature = "fpregs",
            target_feature = "vfp2sp",
            target_feature = "vfp2"
        )
    ))
))]
def_arm_switch!([], []);

#[cfg(target_arch = "riscv64")]
macro_rules! def_riscv64_switch {
    ([$($fp_save:literal),* $(,)?], [$($fp_restore:literal),* $(,)?]) => {
        #[unsafe(naked)]
        unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
            naked_asm!(
                "sd sp, 0x00(a0)",
                "sd ra, 0x08(a0)",
                "sd s0, 0x10(a0)",
                "sd s1, 0x18(a0)",
                "sd s2, 0x28(a0)",
                "sd s3, 0x30(a0)",
                "sd s4, 0x38(a0)",
                "sd s5, 0x40(a0)",
                "sd s6, 0x48(a0)",
                "sd s7, 0x50(a0)",
                "sd s8, 0x58(a0)",
                "sd s9, 0x60(a0)",
                "sd s10, 0x68(a0)",
                "sd s11, 0x70(a0)",
                $($fp_save,)*
                "ld sp, 0x00(a1)",
                "ld ra, 0x08(a1)",
                "ld s0, 0x10(a1)",
                "ld s1, 0x18(a1)",
                "ld s2, 0x28(a1)",
                "ld s3, 0x30(a1)",
                "ld s4, 0x38(a1)",
                "ld s5, 0x40(a1)",
                "ld s6, 0x48(a1)",
                "ld s7, 0x50(a1)",
                "ld s8, 0x58(a1)",
                "ld s9, 0x60(a1)",
                "ld s10, 0x68(a1)",
                "ld s11, 0x70(a1)",
                $($fp_restore,)*
                "ld a0, 0x20(a1)",
                "ret",
            );
        }
    };
}

#[cfg(all(target_arch = "riscv64", target_feature = "d"))]
def_riscv64_switch!(
    [
        "fsd fs0, 0x78(a0)",
        "fsd fs1, 0x80(a0)",
        "fsd fs2, 0x88(a0)",
        "fsd fs3, 0x90(a0)",
        "fsd fs4, 0x98(a0)",
        "fsd fs5, 0xa0(a0)",
        "fsd fs6, 0xa8(a0)",
        "fsd fs7, 0xb0(a0)",
        "fsd fs8, 0xb8(a0)",
        "fsd fs9, 0xc0(a0)",
        "fsd fs10, 0xc8(a0)",
        "fsd fs11, 0xd0(a0)",
    ],
    [
        "fld fs0, 0x78(a1)",
        "fld fs1, 0x80(a1)",
        "fld fs2, 0x88(a1)",
        "fld fs3, 0x90(a1)",
        "fld fs4, 0x98(a1)",
        "fld fs5, 0xa0(a1)",
        "fld fs6, 0xa8(a1)",
        "fld fs7, 0xb0(a1)",
        "fld fs8, 0xb8(a1)",
        "fld fs9, 0xc0(a1)",
        "fld fs10, 0xc8(a1)",
        "fld fs11, 0xd0(a1)",
    ]
);

#[cfg(all(
    target_arch = "riscv64",
    target_feature = "f",
    not(target_feature = "d")
))]
def_riscv64_switch!(
    [
        "fsw fs0, 0x78(a0)",
        "fsw fs1, 0x7c(a0)",
        "fsw fs2, 0x80(a0)",
        "fsw fs3, 0x84(a0)",
        "fsw fs4, 0x88(a0)",
        "fsw fs5, 0x8c(a0)",
        "fsw fs6, 0x90(a0)",
        "fsw fs7, 0x94(a0)",
        "fsw fs8, 0x98(a0)",
        "fsw fs9, 0x9c(a0)",
        "fsw fs10, 0xa0(a0)",
        "fsw fs11, 0xa4(a0)",
    ],
    [
        "flw fs0, 0x78(a1)",
        "flw fs1, 0x7c(a1)",
        "flw fs2, 0x80(a1)",
        "flw fs3, 0x84(a1)",
        "flw fs4, 0x88(a1)",
        "flw fs5, 0x8c(a1)",
        "flw fs6, 0x90(a1)",
        "flw fs7, 0x94(a1)",
        "flw fs8, 0x98(a1)",
        "flw fs9, 0x9c(a1)",
        "flw fs10, 0xa0(a1)",
        "flw fs11, 0xa4(a1)",
    ]
);

#[cfg(all(
    target_arch = "riscv64",
    not(target_feature = "f"),
    not(target_feature = "d")
))]
def_riscv64_switch!([], []);

#[cfg(target_arch = "riscv32")]
macro_rules! def_riscv32_switch {
    ([$($extra_save:literal),* $(,)?], [$($extra_restore:literal),* $(,)?], [$($fp_save:literal),* $(,)?], [$($fp_restore:literal),* $(,)?]) => {
        #[unsafe(naked)]
        unsafe extern "C" fn switch_context(_old: *mut Context, _new: *const Context) {
            naked_asm!(
                "sw sp, 0x00(a0)",
                "sw ra, 0x04(a0)",
                "sw s0, 0x08(a0)",
                "sw s1, 0x0c(a0)",
                $($extra_save,)*
                $($fp_save,)*
                "lw sp, 0x00(a1)",
                "lw ra, 0x04(a1)",
                "lw s0, 0x08(a1)",
                "lw s1, 0x0c(a1)",
                $($extra_restore,)*
                $($fp_restore,)*
                "lw a0, 0x10(a1)",
                "ret",
            );
        }
    };
}

#[cfg(all(
    target_arch = "riscv32",
    not(target_feature = "e"),
    target_feature = "d"
))]
def_riscv32_switch!(
    [
        "sw s2, 0x18(a0)",
        "sw s3, 0x1c(a0)",
        "sw s4, 0x20(a0)",
        "sw s5, 0x24(a0)",
        "sw s6, 0x28(a0)",
        "sw s7, 0x2c(a0)",
        "sw s8, 0x30(a0)",
        "sw s9, 0x34(a0)",
        "sw s10, 0x38(a0)",
        "sw s11, 0x3c(a0)",
    ],
    [
        "lw s2, 0x18(a1)",
        "lw s3, 0x1c(a1)",
        "lw s4, 0x20(a1)",
        "lw s5, 0x24(a1)",
        "lw s6, 0x28(a1)",
        "lw s7, 0x2c(a1)",
        "lw s8, 0x30(a1)",
        "lw s9, 0x34(a1)",
        "lw s10, 0x38(a1)",
        "lw s11, 0x3c(a1)",
    ],
    [
        "fsd fs0, 0x40(a0)",
        "fsd fs1, 0x48(a0)",
        "fsd fs2, 0x50(a0)",
        "fsd fs3, 0x58(a0)",
        "fsd fs4, 0x60(a0)",
        "fsd fs5, 0x68(a0)",
        "fsd fs6, 0x70(a0)",
        "fsd fs7, 0x78(a0)",
        "fsd fs8, 0x80(a0)",
        "fsd fs9, 0x88(a0)",
        "fsd fs10, 0x90(a0)",
        "fsd fs11, 0x98(a0)",
    ],
    [
        "fld fs0, 0x40(a1)",
        "fld fs1, 0x48(a1)",
        "fld fs2, 0x50(a1)",
        "fld fs3, 0x58(a1)",
        "fld fs4, 0x60(a1)",
        "fld fs5, 0x68(a1)",
        "fld fs6, 0x70(a1)",
        "fld fs7, 0x78(a1)",
        "fld fs8, 0x80(a1)",
        "fld fs9, 0x88(a1)",
        "fld fs10, 0x90(a1)",
        "fld fs11, 0x98(a1)",
    ]
);

#[cfg(all(
    target_arch = "riscv32",
    not(target_feature = "e"),
    target_feature = "f",
    not(target_feature = "d")
))]
def_riscv32_switch!(
    [
        "sw s2, 0x18(a0)",
        "sw s3, 0x1c(a0)",
        "sw s4, 0x20(a0)",
        "sw s5, 0x24(a0)",
        "sw s6, 0x28(a0)",
        "sw s7, 0x2c(a0)",
        "sw s8, 0x30(a0)",
        "sw s9, 0x34(a0)",
        "sw s10, 0x38(a0)",
        "sw s11, 0x3c(a0)",
    ],
    [
        "lw s2, 0x18(a1)",
        "lw s3, 0x1c(a1)",
        "lw s4, 0x20(a1)",
        "lw s5, 0x24(a1)",
        "lw s6, 0x28(a1)",
        "lw s7, 0x2c(a1)",
        "lw s8, 0x30(a1)",
        "lw s9, 0x34(a1)",
        "lw s10, 0x38(a1)",
        "lw s11, 0x3c(a1)",
    ],
    [
        "fsw fs0, 0x40(a0)",
        "fsw fs1, 0x44(a0)",
        "fsw fs2, 0x48(a0)",
        "fsw fs3, 0x4c(a0)",
        "fsw fs4, 0x50(a0)",
        "fsw fs5, 0x54(a0)",
        "fsw fs6, 0x58(a0)",
        "fsw fs7, 0x5c(a0)",
        "fsw fs8, 0x60(a0)",
        "fsw fs9, 0x64(a0)",
        "fsw fs10, 0x68(a0)",
        "fsw fs11, 0x6c(a0)",
    ],
    [
        "flw fs0, 0x40(a1)",
        "flw fs1, 0x44(a1)",
        "flw fs2, 0x48(a1)",
        "flw fs3, 0x4c(a1)",
        "flw fs4, 0x50(a1)",
        "flw fs5, 0x54(a1)",
        "flw fs6, 0x58(a1)",
        "flw fs7, 0x5c(a1)",
        "flw fs8, 0x60(a1)",
        "flw fs9, 0x64(a1)",
        "flw fs10, 0x68(a1)",
        "flw fs11, 0x6c(a1)",
    ]
);

#[cfg(all(
    target_arch = "riscv32",
    not(target_feature = "e"),
    not(target_feature = "f"),
    not(target_feature = "d")
))]
def_riscv32_switch!(
    [
        "sw s2, 0x18(a0)",
        "sw s3, 0x1c(a0)",
        "sw s4, 0x20(a0)",
        "sw s5, 0x24(a0)",
        "sw s6, 0x28(a0)",
        "sw s7, 0x2c(a0)",
        "sw s8, 0x30(a0)",
        "sw s9, 0x34(a0)",
        "sw s10, 0x38(a0)",
        "sw s11, 0x3c(a0)",
    ],
    [
        "lw s2, 0x18(a1)",
        "lw s3, 0x1c(a1)",
        "lw s4, 0x20(a1)",
        "lw s5, 0x24(a1)",
        "lw s6, 0x28(a1)",
        "lw s7, 0x2c(a1)",
        "lw s8, 0x30(a1)",
        "lw s9, 0x34(a1)",
        "lw s10, 0x38(a1)",
        "lw s11, 0x3c(a1)",
    ],
    [],
    []
);

#[cfg(all(target_arch = "riscv32", target_feature = "e"))]
def_riscv32_switch!([], [], [], []);

