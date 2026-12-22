#[cfg(any(
    target_arch = "aarch64",
    target_arch = "riscv32",
    target_arch = "riscv64"
))]
use core::arch::asm;
#[cfg(target_arch = "x86")]
use core::arch::x86::{__rdtscp, _mm_lfence, _rdtsc};
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::{__rdtscp, _mm_lfence, _rdtsc};

use core::time::Duration;

use crate::{calibrate::calibrate_tsc_per_us, constlock::ConstLazyLock};

/// Monotonic `no_std` fallback counter for architectures without a universally
/// accessible unprivileged hardware timestamp instruction (e.g. 32-bit ARM across
/// Cortex-M/A/R, or RISC-V builds without `Zicsr`/`Zicntr`).
#[cfg(any(
    target_arch = "arm",
    all(
        any(target_arch = "riscv32", target_arch = "riscv64"),
        not(any(target_feature = "zicntr", target_feature = "zicsr"))
    ),
    not(any(
        target_arch = "x86_64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv32",
        target_arch = "riscv64"
    ))
))]
#[inline]
fn fallback_monotonic_now() -> u64 {
    use core::sync::atomic::Ordering;

    #[cfg(target_has_atomic = "64")]
    {
        use core::sync::atomic::AtomicU64;
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        COUNTER.fetch_add(1, Ordering::Relaxed)
    }

    #[cfg(all(not(target_has_atomic = "64"), target_has_atomic = "32"))]
    {
        use core::sync::atomic::AtomicU32;
        static COUNTER_LO: AtomicU32 = AtomicU32::new(1);
        static COUNTER_HI: AtomicU32 = AtomicU32::new(0);
        let lo = COUNTER_LO.fetch_add(1, Ordering::Relaxed);
        let hi = if lo == u32::MAX {
            COUNTER_HI.fetch_add(1, Ordering::Relaxed)
        } else {
            COUNTER_HI.load(Ordering::Relaxed)
        };
        ((hi as u64) << 32) | (lo as u64)
    }

    #[cfg(not(any(target_has_atomic = "64", target_has_atomic = "32")))]
    {
        // Targets such as thumbv6m (Cortex-M0/M0+) support atomic load/store on AtomicU32 without CAS.
        use core::sync::atomic::AtomicU32;
        static COUNTER: AtomicU32 = AtomicU32::new(1);
        let val = COUNTER.load(Ordering::Relaxed);
        COUNTER.store(val.wrapping_add(1), Ordering::Relaxed);
        val as u64
    }
}

/// Reads a monotonic timestamp tick counter without OS syscalls or privileged CSR access.
#[inline]
pub(crate) fn now() -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    {
        unsafe { _rdtsc() }
    }

    #[cfg(target_arch = "aarch64")]
    {
        // CNTVCT_EL0 is the architectural unprivileged virtual counter (when EL0VCTEN = 1)
        // and is always readable at EL1+.
        let cnt: u64;
        unsafe {
            asm!(
                "mrs {cnt}, cntvct_el0",
                cnt = out(reg) cnt,
                options(nomem, nostack, preserves_flags),
            );
        }
        cnt
    }

    #[cfg(all(
        target_arch = "riscv64",
        any(target_feature = "zicntr", target_feature = "zicsr")
    ))]
    {
        let time: u64;
        unsafe {
            asm!(
                "rdtime {time}",
                time = out(reg) time,
                options(nomem, nostack, preserves_flags),
            );
        }
        time
    }

    #[cfg(all(
        target_arch = "riscv32",
        any(target_feature = "zicntr", target_feature = "zicsr")
    ))]
    {
        loop {
            let hi1: u32;
            let lo: u32;
            let hi2: u32;
            unsafe {
                asm!(
                    "rdtimeh {hi1}",
                    "rdtime {lo}",
                    "rdtimeh {hi2}",
                    hi1 = out(reg) hi1,
                    lo = out(reg) lo,
                    hi2 = out(reg) hi2,
                    options(nomem, nostack, preserves_flags),
                );
            }
            if hi1 == hi2 {
                return ((hi2 as u64) << 32) | (lo as u64);
            }
        }
    }

    #[cfg(any(
        target_arch = "arm",
        all(
            any(target_arch = "riscv32", target_arch = "riscv64"),
            not(any(target_feature = "zicntr", target_feature = "zicsr"))
        ),
        not(any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv32",
            target_arch = "riscv64"
        ))
    ))]
    {
        fallback_monotonic_now()
    }
}

pub(crate) static CLOCKFREQ_PER_MICRO_SEC: ConstLazyLock<u64> =
    ConstLazyLock::new(calibrate_tsc_per_us);

const NANOS_TO_SECS: u64 = 1_000_000_000;

#[inline]
pub(crate) fn cycles_to_ns(cycles: u64) -> u64 {
    let cf = (*CLOCKFREQ_PER_MICRO_SEC).saturating_mul(1_000_000);
    if cf == 0 {
        return 0;
    }

    cycles.saturating_mul(NANOS_TO_SECS).saturating_div(cf)
}

#[inline]
pub(crate) fn ms_to_cycle(ns: u128) -> u64 {
    let cf = (*CLOCKFREQ_PER_MICRO_SEC).saturating_mul(1_000_000);
    if cf == 0 {
        return 0;
    }

    ns.saturating_mul(cf as u128)
        .saturating_div(NANOS_TO_SECS as u128)
        .min(u64::MAX as u128) as u64
}

pub(crate) fn measure<F, R>(func: F) -> (R, Duration)
where
    F: FnOnce() -> R,
{
    let start = now_serialized_start();
    let result = func();
    let elapsed_ms = cycles_to_ns(now_serialized_end().saturating_sub(start));

    (result, Duration::from_nanos(elapsed_ms))
}

/// Serialized timestamp read for cycle-accurate start-of-window microbenchmarks.
#[inline(always)]
pub(crate) fn now_serialized_start() -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    unsafe {
        _mm_lfence();
        let tsc = _rdtsc();
        _mm_lfence();
        tsc
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
    {
        now()
    }
}

/// Serialized timestamp read for cycle-accurate end-of-window microbenchmarks.
#[inline(always)]
pub(crate) fn now_serialized_end() -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    unsafe {
        let mut aux: u32 = 0;
        let tsc = __rdtscp(&raw mut aux);
        _mm_lfence();
        tsc
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
    {
        now()
    }
}
