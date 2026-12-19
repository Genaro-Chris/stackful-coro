use core::{ops::BitOr, ptr::null, time::Duration};

use crate::{syscall, syscallconstants::SyscallConstants};

pub(crate) const FUTEX_ETIMEDOUT: i64 = -110;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct FutexFlags(u64);

impl FutexFlags {
    pub fn bit(&self) -> u64 {
        self.0
    }

    pub const WAIT: Self = Self(0);
    pub const WAKE: Self = Self(1);
    pub const FD: Self = Self(2);
    pub const REQUEUE: Self = Self(3);
    pub const CMP_REQUEUE: Self = Self(4);
    pub const WAKE_OP: Self = Self(5);
    pub const LOCK_PI: Self = Self(6);
    pub const UNLOCK_PI: Self = Self(7);
    pub const TRYLOCK_PI: Self = Self(8);
    pub const WAIT_BITSET: Self = Self(9);
    pub const PRIVATE_FLAG: Self = Self(128);
    pub const CLOCK_REALTIME: Self = Self(256);
    pub const BITSET_MATCH_ANY: Self = Self(0xffffffff);
}

impl BitOr for FutexFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

fn futex(addr: u64, flags: FutexFlags, count: u32, timeout: *const Timespec, bitset: u32) -> i64 {
    syscall!(
        SyscallConstants::futex,
        addr as i64,
        flags.bit() as i64,
        count as i64,
        timeout as i64,
        0,
        bitset as i64
    )
}

pub(crate) fn futex_wake(addr: *mut u32, count: u32, op: FutexFlags, bitset: u32) -> i64 {
    futex(addr as u64, op, count, null(), bitset)
}

pub(crate) fn futex_wait(addr: *mut u32, count: u32, op: FutexFlags, bitset: u32) -> i64 {
    futex(addr as u64, op, count, null(), bitset)
}

const MAX_NANOS: i64 = 999999999;

pub(crate) fn futex_wait_for(
    addr: *mut u32,
    count: u32,
    op: FutexFlags,
    bitset: u32,
    dur: Duration,
) -> i64 {
    let mut nanos = dur.subsec_nanos() as i64;
    let mut seconds = dur.as_secs().min(i64::MAX as u64) as i64;

    // Clamp the value
    while nanos > MAX_NANOS {
        nanos -= 1_000_000_000;
        seconds += 1;
    }

    let time = Timespec {
        tv_sec: seconds,
        tv_nsec: nanos,
    };
    futex(addr as u64, op, count, &time, bitset)
}
