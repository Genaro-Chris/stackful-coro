use core::{ops::BitOr, ptr::null_mut};

use crate::{syscall, syscallconstants::SyscallConstants};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct ProtFlags(i64);

impl ProtFlags {
    pub const READ: Self = Self(0x1);
    pub const WRITE: Self = Self(0x2);
    pub const EXEC: Self = Self(0x4);
    pub const NONE: Self = Self(0x0);
}

impl BitOr for ProtFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct MapFlags(i64);

impl MapFlags {
    pub const SHARED: Self = Self(0x01);
    pub const PRIVATE: Self = Self(0x02);
    pub const SHARED_VALIDATE: Self = Self(0x03);
    pub const TYPE: Self = Self(0x0f);
    pub const FIXED: Self = Self(0x10);
    pub const ANONYMOUS: Self = Self(0x20);
    pub const NORESERVE: Self = Self(0x4000);
    pub const GROWSDOWN: Self = Self(0x0100);
    pub const DENYWRITE: Self = Self(0x0800);
    pub const EXECUTABLE: Self = Self(0x1000);
    pub const LOCKED: Self = Self(0x2000);
    pub const POPULATE: Self = Self(0x8000);
    pub const NONBLOCK: Self = Self(0x10000);
    pub const STACK: Self = Self(0x20000);
    pub const HUGETLB: Self = Self(0x40000);
    pub const SYNC: Self = Self(0x80000);
    pub const FIXED_NOREPLACE: Self = Self(0x100000);
    pub const FILE: Self = Self(0);
}

impl BitOr for MapFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

pub(crate) fn mmap(size: usize, prot: ProtFlags, map: MapFlags) -> *mut () {
    let addr = syscall!(SyscallConstants::mmap, 0, size as i64, prot.0, map.0, -1, 0);

    if (-4095..0).contains(&addr) {
        return null_mut();
    }
    addr as *mut ()
}

pub(crate) fn stack_allocate(size: usize) -> *mut () {
    mmap(
        size,
        ProtFlags::READ | ProtFlags::WRITE,
        MapFlags::ANONYMOUS | MapFlags::PRIVATE | MapFlags::GROWSDOWN | MapFlags::STACK,
    )
}

pub(crate) fn munmap(ptr: *mut (), len: usize) {
    syscall!(SyscallConstants::munmap, ptr as i64, len as i64);
}
