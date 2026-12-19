use core::arch::asm;

#[cfg(target_arch = "x86")]
use core::arch::x86::__cpuid;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::__cpuid;

/// Iteration count for unprivileged spin-loop calibration fallbacks.
#[cfg(any(
    target_arch = "x86_64",
    target_arch = "x86",
    target_arch = "arm",
    target_arch = "riscv32",
    target_arch = "riscv64"
))]
const CALIBRATION_SPINS: u64 = 5_000_000;

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
#[inline(always)]
pub fn __rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {

        asm!(
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nostack, nomem, preserves_flags)
        );
    }
    (lo as u64) | ((hi as u64) << 32)
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
#[inline]
unsafe fn read_tsc_ordered() -> u64 {
    #[cfg(target_arch = "x86")]
    use core::arch::x86::__rdtscp;
    #[cfg(target_arch = "x86_64")]
    use core::arch::x86_64::__rdtscp;

    unsafe {
        let mut aux = 0u32;
        let _ = __rdtsc();
        __rdtscp(&mut aux)
    }
}

/// Reads the unprivileged virtual timer count on AArch64 (`CNTVCT_EL0`).
#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn read_aarch64_ticks() -> u64 {
    let ticks: u64;
    unsafe {
        asm!(
            "mrs {0}, cntvct_el0",
            out(reg) ticks,
            options(nomem, nostack, preserves_flags)
        );
    }
    ticks
}

/// Reads the unprivileged 64-bit cycle counter on RISC-V (`rdcycle` / `rdcycleh`).
#[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
#[inline(always)]
fn read_riscv_cycles() -> u64 {
    #[cfg(target_arch = "riscv64")]
    unsafe {
        let cycles: u64;
        asm!(
            "rdcycle {0}",
            out(reg) cycles,
            options(nomem, nostack, preserves_flags)
        );
        cycles
    }

    #[cfg(target_arch = "riscv32")]
    unsafe {
        let mut hi1: u32;
        let mut lo: u32;
        let mut hi2: u32;
        // Loop prevents 64-bit tearing if `cycle` overflows into `cycleh` mid-read
        loop {
            asm!("rdcycleh {0}", out(reg) hi1, options(nomem, nostack, preserves_flags));
            asm!("rdcycle {0}", out(reg) lo, options(nomem, nostack, preserves_flags));
            asm!("rdcycleh {0}", out(reg) hi2, options(nomem, nostack, preserves_flags));
            if hi1 == hi2 {
                break;
            }
        }
        ((hi1 as u64) << 32) | (lo as u64)
    }
}

/// Reads the unprivileged 32-bit cycle counter on ARMv7-A/R (`PMCCNTR`).
/// Requires `PMUSERENR.EN = 1` when executed in unprivileged user mode (EL0).
#[cfg(all(target_arch = "arm", not(target_feature = "mclass")))]
#[inline(always)]
fn read_arm_cycles() -> u64 {
    let cycles: u32;
    unsafe {
        // MRC p15, 0, <Rt>, c9, c13, 0 -> Read PMCCNTR
        asm!(
            "mrc p15, 0, {0}, c9, c13, 0",
            out(reg) cycles,
            options(nomem, nostack, preserves_flags)
        );
    }
    cycles as u64
}

/// Reads the current raw hardware tick/cycle count across supported architectures.
#[inline(always)]
pub fn read_ticks() -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    unsafe {
        read_tsc_ordered()
    }

    #[cfg(target_arch = "aarch64")]
    {
        read_aarch64_ticks()
    }

    #[cfg(all(target_arch = "arm", not(target_feature = "mclass")))]
    {
        read_arm_cycles()
    }

    #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
    {
        read_riscv_cycles()
    }

    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        all(target_arch = "arm", not(target_feature = "mclass")),
        target_arch = "aarch64",
        target_arch = "riscv32",
        target_arch = "riscv64"
    )))]
    {
        0
    }
}

/// Computes elapsed microseconds between `start` and `end` raw tick readings,
/// safely handling 32-bit `PMCCNTR` wrap-around on 32-bit ARM.
#[inline]
pub fn elapsed_us(start: u64, end: u64, ticks_per_us: u64) -> u64 {
    let divisor = ticks_per_us.max(1);

    #[cfg(all(target_arch = "arm", not(target_feature = "mclass")))]
    let delta = (end as u32).wrapping_sub(start as u32) as u64;

    #[cfg(not(all(target_arch = "arm", not(target_feature = "mclass"))))]
    let delta = end.wrapping_sub(start);

    delta / divisor
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn calibrate_x86_tsc_linux() -> Option<u64> {
    use crate::{syscall, syscallconstants::SyscallConstants};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    const CLOCK_MONOTONIC: i64 = 1;
    let mut ts0 = Timespec::default();
    let mut ts1 = Timespec::default();
    let req = Timespec {
        tv_sec: 0,
        tv_nsec: 10_000_000, // 10 ms calibration window
    };

    let tsc0 = unsafe { read_tsc_ordered() };
    if syscall!(SyscallConstants::clock_gettime, CLOCK_MONOTONIC, &raw mut ts0 as i64) != 0 {
        return None;
    }

    let _ = syscall!(SyscallConstants::nanosleep, &raw const req as i64, 0);

    let tsc1 = unsafe { read_tsc_ordered() };
    if syscall!(SyscallConstants::clock_gettime, CLOCK_MONOTONIC, &raw mut ts1 as i64) != 0 {
        return None;
    }

    let elapsed_ns = ((ts1.tv_sec - ts0.tv_sec) * 1_000_000_000
        + (ts1.tv_nsec - ts0.tv_nsec)) as u64;
    let elapsed_tsc = tsc1.saturating_sub(tsc0);

    if elapsed_ns == 0 || elapsed_tsc == 0 {
        return None;
    }

    let per_us = (elapsed_tsc * 1_000) / elapsed_ns;
    (per_us > 0).then_some(per_us)
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
fn calibrate_x86_tsc_fallback() -> u64 {
    unsafe {
        use core::hint::black_box;

        let start = read_tsc_ordered();

        for i in 1..=CALIBRATION_SPINS {
            black_box(i);
        }

        let end = read_tsc_ordered();
        let elapsed_ticks = end.saturating_sub(start);

        if elapsed_ticks == 0 {
            return 900;
        }

        (elapsed_ticks / 1000).max(100)
    }
}

/// Generic unprivileged spin-loop calibration for architectures lacking frequency registers.
#[cfg(any(
    all(target_arch = "arm", not(target_feature = "mclass")),
    target_arch = "riscv32",
    target_arch = "riscv64"
))]
fn calibrate_spin_fallback<F: Fn() -> u64>(read_counter: F, default_per_us: u64) -> u64 {
    use core::hint::black_box;

    let start = read_counter();
    for i in 1..=CALIBRATION_SPINS {
        black_box(i);
    }
    let end = read_counter();

    #[cfg(all(target_arch = "arm", not(target_feature = "mclass")))]
    let elapsed_ticks = (end as u32).wrapping_sub(start as u32) as u64;

    #[cfg(not(all(target_arch = "arm", not(target_feature = "mclass"))))]
    let elapsed_ticks = end.wrapping_sub(start);

    if elapsed_ticks == 0 {
        return default_per_us;
    }

    (elapsed_ticks / 1000).max(1)
}

/// Calibrates timer ticks per microsecond across supported targets.
/// Uses Linux syscalls when available on `x86_64`, falling back to CPUID or
/// unprivileged cycle-counter spin calibration for bare-metal (`no_std`) environments.
pub(crate) fn calibrate_tsc_per_us() -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    {
        /* #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(per_us) = calibrate_x86_tsc_linux() {
            return per_us;
        } */

        let res15 = __cpuid(0x15);

        if res15.eax != 0 && res15.ebx != 0 {
            let c_hz = res15.ecx as u64;

            if c_hz != 0 {
                let tsc_hz = c_hz.saturating_mul(res15.ebx as u64) / res15.eax as u64;
                let per_us = tsc_hz / 1_000_000; // Convert to ticks per microsecond
                if per_us != 0 {
                    return per_us;
                }
            }
        }

        let res16 = __cpuid(0x16);
        let base_mhz = (res16.eax & 0xFFFF) as u64;
        if base_mhz != 0 {
            return base_mhz;
        }

        calibrate_x86_tsc_fallback()
    }

    #[cfg(target_arch = "aarch64")]
    {
        // CNTFRQ_EL0 is readable at EL1+ and at EL0 whenever CNTKCTL_EL1.EL0VCTEN/EL0PCTEN is set.
        let freq_hz: u64;
        unsafe {
            asm!(
                "mrs {freq}, cntfrq_el0",
                freq = out(reg) freq_hz,
                options(nomem, nostack, preserves_flags),
            );
        }
        if freq_hz == 0 {
            0
        } else {
            (freq_hz / 1_000_000).max(1)
        }
    }

    #[cfg(target_arch = "arm")]
    {
        #[cfg(not(target_feature = "mclass"))]
        {
            calibrate_spin_fallback(read_arm_cycles, ARM_DEFAULT_TICKS_PER_US)
        }
        #[cfg(target_feature = "mclass")]
        {
            ARM_DEFAULT_TICKS_PER_US
        }
    }

    #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
    {
        calibrate_spin_fallback(read_riscv_cycles, RISCV_DEFAULT_TICKS_PER_US)
    }

    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv32",
        target_arch = "riscv64"
    )))]
    {
        1
    }
}
