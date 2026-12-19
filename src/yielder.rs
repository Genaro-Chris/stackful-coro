use core::{
    arch::asm,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
    time::Duration,
};

use crate::{
    futex::{FutexFlags, futex_wait, futex_wait_for, futex_wake},
    time::CLOCKFREQ_PER_MICRO_SEC,
};

#[inline]
fn before(a: u64, b: u64) -> bool {
    (b as i64 - a as i64) > 0
}

struct CpuID {
    eax: u32,
    ebx: u32,
    ecx: u32,
    edx: u32,
}

impl CpuID {
    fn new(a: u32, b: u32, c: u32, d: u32) -> Self {
        Self {
            eax: a,
            ebx: b,
            ecx: c,
            edx: d,
        }
    }
}

#[inline]
fn cpuid_count(leaf: u32, sub_leaf: u32) -> CpuID {
    let eax: u32;
    let ebx: u32;
    let ecx: u32;
    let edx: u32;

    #[cfg(target_arch = "x86")]
    unsafe {
        asm!(
            "mov {0}, ebx",
            "cpuid",
            "xchg {0}, ebx",
            out(reg) ebx,
            inout("eax") leaf => eax,
            inout("ecx") sub_leaf => ecx,
            out("edx") edx,
            options(nostack, preserves_flags),
        );
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        asm!(
            "mov {0:r}, rbx",
            "cpuid",
            "xchg {0:r}, rbx",
            out(reg) ebx,
            inout("eax") leaf => eax,
            inout("ecx") sub_leaf => ecx,
            out("edx") edx,
            options(nostack, preserves_flags),
        );
    }

    CpuID::new(eax, ebx, ecx, edx)
}

fn cpuid(leaf: u32) -> CpuID {
    cpuid_count(leaf, 0)
}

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

fn cpu_pause() {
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

#[derive(Debug)]
pub struct Yielder {
    nb_pauses: AtomicU64,
    lock_impl: AtomicU32,
}

impl Yielder {
    pub fn new() -> Self {
        Self {
            nb_pauses: AtomicU64::new(1),
            lock_impl: AtomicU32::new(0),
        }
    }

    pub fn new_locked() -> Self {
        Self {
            nb_pauses: AtomicU64::new(1),
            lock_impl: AtomicU32::new(1),
        }
    }
}

impl Yielder {
    const MAX_PAUSES: u64 = 64;

    fn poll_delay(clocks: u64) {
        let end_time = __rdtsc() + clocks;
        while before(__rdtsc(), end_time) {
            cpu_pause();
        }
    }

    fn do_yield_expo_and_jitter(&self) {
        let mut nb_pauses = self.nb_pauses.load(Ordering::Acquire);
        let max_cycles: u64 = *CLOCKFREQ_PER_MICRO_SEC;
        let begin_tsc = __rdtsc();
        let end_tsc = begin_tsc + max_cycles; // Max duration of the yield
        // jitter is in the range of [0;nbPauses-1].
        // We can use bitwise AND since nbPauses is a power of 2.
        let jitter = (begin_tsc & (nb_pauses - 1)) as isize;
        // So subtracting we get a value between [1;nbPauses]
        let nb_pauses_this_loop = (nb_pauses) as isize - jitter;
        for _ in 1..=nb_pauses_this_loop {
            if !before(__rdtsc(), end_tsc) {
                break;
            }
            cpu_pause();
        }

        if nb_pauses < Self::MAX_PAUSES {
            nb_pauses <<= 1;
        }

        self.nb_pauses.store(nb_pauses, Ordering::Release);
    }

    fn do_yield_impl(&self, comparison: u32) {
        self.do_yield_expo_and_jitter();
        if self.nb_pauses.load(Ordering::Acquire) >= Self::MAX_PAUSES {
            futex_wait(
                self.lock_impl.as_ptr(),
                comparison,
                FutexFlags::WAIT_BITSET | FutexFlags::PRIVATE_FLAG,
                !0u32,
            );
            self.nb_pauses.store(1, Ordering::Release);
        }
    }

    pub fn is_locked(&self) -> bool {
        self.lock_impl.load(Ordering::Relaxed) == 1
    }

    pub fn lock(&self) {
        while self.lock_impl.swap(1, Ordering::Acquire) != 0 {
            self.do_yield_impl(1);
            if self.lock_impl.load(Ordering::Relaxed) == 0 {
                break;
            }
        }
    }

    pub fn lock_for(&self, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        if self.lock_impl.swap(1, Ordering::Acquire) != 0 {
            futex_wait_for(
                self.lock_impl.as_ptr(),
                1,
                FutexFlags::WAIT | FutexFlags::PRIVATE_FLAG,
                0,
                dur,
            );
        }
    }

    pub fn unlock(&self) {
        self.lock_impl.store(0, Ordering::Release);
        futex_wake(
            self.lock_impl.as_ptr(),
            1,
            FutexFlags::WAKE | FutexFlags::PRIVATE_FLAG,
            0,
        );
    }
}
