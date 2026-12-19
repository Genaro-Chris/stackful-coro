use core::arch::asm;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{__cpuid, __cpuid_count};

use crate::time::now;

/// Hardware idle strategy across architectures, supporting unprivileged and
/// bare-metal (`no_std`) environments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleBackend {
    /// x86-64 Intel WAITPKG (`umonitor` / `umwait`). Unprivileged and bare-metal safe when supported.
    IntelUmwait,
    /// x86-64 AMD `monitorx` / `mwaitx`. Unprivileged and bare-metal safe when supported.
    AmdMwaitx,
    /// Generic spin-wait with exponential backoff (`pause` on x86/x86_64, arch fallback elsewhere).
    SpinPause,
    /// 32-bit ARM `wfi` (Wait For Interrupt).
    /// Safe on Cortex-M / bare-metal PL1+ (and PL0 if `SCTLR.nTWI = 1`); traps in unprivileged A/R-profile when `nTWI = 0`.
    ArmWfi,
    /// 32-bit ARM `wfe` (Wait For Event).
    /// Safe on Cortex-M / bare-metal and unprivileged A/R-profile when `SCTLR.nTWE = 1`.
    ArmWfe,
    /// 32-bit ARM `yield` spin-wait with exponential backoff (falls back to `spin_loop` pre-ARMv6K).
    /// Unconditionally unprivileged- and bare-metal-safe.
    ArmYield,
    /// ARM64 `wfet` (ARMv8.7-A `FEAT_WFxT` Wait For Event with Timeout against `CNTVCT_EL0`).
    /// Safe in bare-metal EL1+ and unprivileged EL0 when `SCTLR_EL1.nTWE = 1` and `FEAT_WFxT` is present.
    Arm64Wfet,
    /// ARM64 `wfi` (Wait For Interrupt).
    /// Safe in bare-metal EL1+ (and EL0 if `SCTLR_EL1.nTWI = 1`); traps at EL0 when `nTWI = 0` (e.g. Linux).
    Arm64Wfi,
    /// ARM64 `wfe` (Wait For Event).
    /// Safe in bare-metal EL1+ and unprivileged EL0 when `SCTLR_EL1.nTWE = 1`.
    Arm64Wfe,
    /// ARM64 `yield` spin-wait with exponential backoff.
    /// Unconditionally unprivileged- and bare-metal-safe.
    Arm64Yield,
    /// RISC-V `wfi` (Wait For Interrupt).
    /// Safe in bare-metal M-mode (and S-mode when `mstatus.TW = 0`); illegal instruction in U-mode.
    RiscvWfi,
    /// RISC-V `Zawrs` (`lr.{w,d}` + `wrs.sto`) bounded wait on reservation set.
    /// Safe in unprivileged U-mode, S-mode, and M-mode when `Zawrs` and `A` extensions are supported.
    RiscvWrsSto,
    /// RISC-V `Zihintpause` (`pause` = `0x0100000f` / `fence w, 0`) spin-wait with exponential backoff.
    /// Unconditionally unprivileged- and bare-metal-safe on RV32 and RV64 (executes as harmless `fence` if `Zihintpause` is absent).
    RiscvPause,
}

#[cfg(target_arch = "x86_64")]
#[repr(align(64))]
struct CacheAlignedWord(u64);

#[cfg(target_arch = "x86_64")]
static IDLE_MONITOR_WORD: CacheAlignedWord = CacheAlignedWord(0);

#[inline(always)]
fn backoff_spin_until(deadline_tsc: u64, mut hint: impl FnMut()) {
    let mut backoff = 1u32;
    while now() < deadline_tsc {
        for _ in 0..backoff {
            hint();
        }
        backoff = if backoff < 64 { backoff << 1 } else { 64 };
    }
}

#[cfg(target_arch = "arm")]
macro_rules! arm_hint_or_spin {
    ($inst:literal) => {
        #[cfg(any(
            target_feature = "v6k",
            target_feature = "v7",
            target_feature = "v8",
            target_feature = "mclass",
            target_feature = "rclass",
            target_feature = "aclass"
        ))]
        unsafe {
            asm!($inst, options(nomem, nostack, preserves_flags));
        }
        #[cfg(not(any(
            target_feature = "v6k",
            target_feature = "v7",
            target_feature = "v8",
            target_feature = "mclass",
            target_feature = "rclass",
            target_feature = "aclass"
        )))]
        core::hint::spin_loop();
    };
}

#[cfg(target_arch = "arm")]
#[inline(always)]
fn arm_yield_hint() {
    arm_hint_or_spin!("yield");
}

#[cfg(target_arch = "arm")]
#[inline(always)]
fn arm_wfe() {
    arm_hint_or_spin!("wfe");
}

#[cfg(target_arch = "arm")]
#[inline(always)]
fn arm_wfi() {
    arm_hint_or_spin!("wfi");
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn arm64_yield_hint() {
    unsafe {
        asm!("yield", options(nomem, nostack, preserves_flags));
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn arm64_wfet(deadline_tsc: u64) {
    #[cfg(target_feature = "wfxt")]
    unsafe {
        asm!(
            "wfet {deadline}",
            deadline = in(reg) deadline_tsc,
            options(nomem, nostack, preserves_flags),
        );
    }
    #[cfg(not(target_feature = "wfxt"))]
    unsafe {
        // `wfet x0` encoding (FEAT_WFxT): 0xd5031000 | Rd (x0 = 0)
        asm!(
            ".inst 0xd5031000",
            in("x0") deadline_tsc,
            options(nomem, nostack, preserves_flags),
        );
    }
}

#[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
#[inline(always)]
fn riscv_pause_hint() {
    // `pause` (Zihintpause = `fence w, 0`, 0x0100000f); executes as harmless `fence` if unsupported.
    unsafe {
        asm!(
            ".insn i 0x0f, 0, x0, x0, 0x010",
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
#[inline]
fn riscv_wrs_sto_until(deadline_tsc: u64) {
    #[cfg(target_feature = "a")]
    {
        let dummy_watch_var: usize = 0;
        let watch_ptr = &dummy_watch_var as *const usize;

        while now() < deadline_tsc {
            let _observed: usize;
            unsafe {
                #[cfg(target_arch = "riscv64")]
                asm!(
                    "lr.d {observed}, ({ptr})",
                    // `wrs.sto` (Zawrs): 0x01d00073
                    ".insn i 0x73, 0, x0, x0, 0x01d",
                    ptr = in(reg) watch_ptr,
                    observed = out(reg) _observed,
                    options(nostack, preserves_flags),
                );
                #[cfg(target_arch = "riscv32")]
                asm!(
                    "lr.w {observed}, ({ptr})",
                    // `wrs.sto` (Zawrs): 0x01d00073
                    ".insn i 0x73, 0, x0, x0, 0x01d",
                    ptr = in(reg) watch_ptr,
                    observed = out(reg) _observed,
                    options(nostack, preserves_flags),
                );
            }
        }
    }
    #[cfg(not(target_feature = "a"))]
    backoff_spin_until(deadline_tsc, riscv_pause_hint);
}

#[inline(always)]
fn current_arch_spin_hint() {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    unsafe {
        asm!("pause", options(nomem, nostack, preserves_flags));
    }
    #[cfg(target_arch = "arm")]
    arm_yield_hint();
    #[cfg(target_arch = "aarch64")]
    arm64_yield_hint();
    #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
    riscv_pause_hint();
    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv32",
        target_arch = "riscv64"
    )))]
    core::hint::spin_loop();
}

impl IdleBackend {
    /// Detects an unprivileged- and bare-metal-safe idle strategy for the current
    /// architecture without privileged register reads, OS syscalls, or `std`.
    pub(crate) fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            let max_leaf = __cpuid(0).eax;

            // 1. Check Intel WAITPKG (CPUID EAX=07H, ECX=0: ECX bit 5)
            if max_leaf >= 7 {
                let leaf7 = __cpuid_count(7, 0);
                if (leaf7.ecx & (1 << 5)) != 0 {
                    return IdleBackend::IntelUmwait;
                }
            }

            // 2. Check AMD MWAITX (CPUID EAX=80000001H: ECX bit 29)
            let max_ext_leaf = __cpuid(0x8000_0000).eax;
            if max_ext_leaf >= 0x8000_0001 {
                let ext1 = __cpuid(0x8000_0001);
                if (ext1.ecx & (1 << 29)) != 0 {
                    return IdleBackend::AmdMwaitx;
                }
            }
            IdleBackend::SpinPause
        }

        #[cfg(target_arch = "arm")]
        {
            // Avoid CP15/SCS ID reads and default to `yield`, which never traps in PL0/Thread mode.
            IdleBackend::ArmYield
        }

        #[cfg(target_arch = "aarch64")]
        {
            // Avoid reading ID_AA64ISAR2_EL1 at runtime: it is EL1-privileged and traps in bare-metal EL0.
            #[cfg(target_feature = "wfxt")]
            {
                IdleBackend::Arm64Wfet
            }
            #[cfg(not(target_feature = "wfxt"))]
            {
                IdleBackend::Arm64Yield
            }
        }

        #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
        {
            // Avoid reading `misa` CSR at runtime: it is M-mode privileged and traps in S/U-mode.
            #[cfg(all(target_feature = "zawrs", target_feature = "a"))]
            {
                IdleBackend::RiscvWrsSto
            }
            #[cfg(not(all(target_feature = "zawrs", target_feature = "a")))]
            {
                IdleBackend::RiscvPause
            }
        }

        #[cfg(not(any(
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv32",
            target_arch = "riscv64"
        )))]
        {
            IdleBackend::SpinPause
        }
    }

    /// Put the hardware thread into a low-power state until `deadline_tsc`
    #[inline]
    pub(crate) fn sleep_until_tsc(self, deadline_tsc: u64) {
        let start = now();
        if start >= deadline_tsc {
            return;
        }

        match self {
            #[cfg(target_arch = "x86_64")]
            IdleBackend::IntelUmwait => unsafe {
                let watch_ptr = &raw const IDLE_MONITOR_WORD.0;
                while now() < deadline_tsc {
                    // Arm address monitor on an isolated, never-written 64-byte cache line
                    asm!(
                        ".byte 0xf3, 0x0f, 0xae, 0xf0",
                        in("rax") watch_ptr,
                        options(nostack, preserves_flags)
                    );
                    // Re-check TSC after arming monitor
                    if now() < deadline_tsc {
                        let eax = deadline_tsc as u32;
                        let edx = (deadline_tsc >> 32) as u32;
                        // ECX = 0 selects C0.2 (deeper power saving, slightly slower wake)
                        // ECX = 1 selects C0.1 (lighter power saving, faster wake)
                        asm!(
                            ".byte 0xf2, 0x0f, 0xae, 0xf1",
                            in("ecx") 0u32,
                            in("eax") eax,
                            in("edx") edx,
                            options(nostack)
                        );
                    }
                }
            },
            #[cfg(target_arch = "x86_64")]
            IdleBackend::AmdMwaitx => unsafe {
                let watch_ptr = &raw const IDLE_MONITOR_WORD.0;
                loop {
                    let cur = now();
                    if cur >= deadline_tsc {
                        break;
                    }
                    let delta = deadline_tsc - cur;
                    // MWAITX uses a 32-bit countdown timer in EBX (when ECX bit 1 is set)
                    let timer_ticks = delta.min(u32::MAX as u64) as u32;

                    asm!(
                        ".byte 0x0f, 0x01, 0xfa",
                        in("rax") watch_ptr,
                        in("rcx") 0u64,
                        in("rdx") 0u64,
                        options(nostack, preserves_flags)
                    );
                    if now() < deadline_tsc {
                        // Save rbx in r8 because LLVM forbids using rbx as an asm! operand,
                        // keeping rsp untouched (`options(nostack)`) for Win64 SEH and SysV redzone safety.
                        // `lateout("r8")` prevents LLVM from assigning `ticks` to `r8d`.
                        let _saved_rbx: u64;
                        asm!(
                            "mov r8, rbx",
                            "mov ebx, {ticks:e}",
                            ".byte 0x0f, 0x01, 0xfb",
                            "mov rbx, r8",
                            ticks = in(reg) timer_ticks,
                            in("eax") 0x0u32,
                            in("ecx") 0x2u32,
                            lateout("r8") _saved_rbx,
                            options(nostack),
                        );
                    }
                }
            },
            IdleBackend::SpinPause => {
                // 64 pauses * ~140 cycles ~= 9,000 cycles
                const BURST_CYCLES: u64 = 9_000;
                let mut remaining = deadline_tsc.saturating_sub(now());
                loop {
                    if remaining > BURST_CYCLES {
                        pause_burst_64();
                    } else {
                        current_arch_spin_hint();
                    }

                    if remaining == 0 {
                        break;
                    }

                    remaining = deadline_tsc.saturating_sub(now());
                }
            }
            #[cfg(target_arch = "arm")]
            IdleBackend::ArmWfi => {
                while now() < deadline_tsc {
                    arm_wfi();
                }
            }
            #[cfg(target_arch = "arm")]
            IdleBackend::ArmWfe => {
                while now() < deadline_tsc {
                    arm_wfe();
                }
            }
            #[cfg(target_arch = "arm")]
            IdleBackend::ArmYield => {
                backoff_spin_until(deadline_tsc, arm_yield_hint);
            }
            #[cfg(target_arch = "aarch64")]
            IdleBackend::Arm64Wfet => {
                while now() < deadline_tsc {
                    arm64_wfet(deadline_tsc);
                }
            }
            #[cfg(target_arch = "aarch64")]
            IdleBackend::Arm64Wfi => {
                while now() < deadline_tsc {
                    unsafe {
                        asm!("wfi", options(nomem, nostack, preserves_flags));
                    }
                }
            }
            #[cfg(target_arch = "aarch64")]
            IdleBackend::Arm64Wfe => {
                while now() < deadline_tsc {
                    unsafe {
                        asm!("wfe", options(nomem, nostack, preserves_flags));
                    }
                }
            }
            #[cfg(target_arch = "aarch64")]
            IdleBackend::Arm64Yield => {
                backoff_spin_until(deadline_tsc, arm64_yield_hint);
            }
            #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
            IdleBackend::RiscvWfi => {
                while now() < deadline_tsc {
                    unsafe {
                        asm!("wfi", options(nomem, nostack, preserves_flags));
                    }
                }
            }
            #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
            IdleBackend::RiscvWrsSto => {
                riscv_wrs_sto_until(deadline_tsc);
            }
            #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
            IdleBackend::RiscvPause => {
                backoff_spin_until(deadline_tsc, riscv_pause_hint);
            }
            // `SpinPause` and any variant belonging to another architecture fall back to a
            // safe unprivileged spin-wait on the current target.
            _ => {
                backoff_spin_until(deadline_tsc, current_arch_spin_hint);
            }
        }
    }
}

#[inline(always)]
fn pause_burst_64() {
    unsafe {
        // 64 consecutive pause instructions (~9,000 cycles on Whiskey Lake)
        core::arch::asm!(
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            "pause; pause; pause; pause; pause; pause; pause; pause;",
            options(nomem, nostack)
        );
    }
}
