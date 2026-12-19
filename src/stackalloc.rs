use core::ptr::NonNull;

use crate::mem::{munmap, stack_allocate};

pub(crate) struct StackAllocation {
    tptr: NonNull<u8>,
    count: usize,
}

impl StackAllocation {
    pub(crate) fn new<const N: usize>() -> Self {
        Self {
            count: N,
            tptr: NonNull::new(stack_allocate(N).cast()).expect("Expected nonnull ptr"),
        }
    }

    pub(crate) const fn new_empty() -> Self {
        Self {
            count: 0,
            tptr: NonNull::dangling(),
        }
    }

    pub(crate) fn reset(&mut self) {
        unsafe { self.tptr.as_ptr().write_bytes(0, self.count / size_of::<u8>()) };
    }

    pub(crate) fn reset_range(&mut self, start: usize, length: isize) {
        unsafe {
            let start = start.saturating_add_signed(length);
            assert!(start <= self.count, "Start offset out of bounds");
            self.tptr
                .as_ptr()
                .add(start)
                .write_bytes(0, self.count - start);
        };
    }
}

impl StackAllocation {
    pub(crate) fn as_ptr(&self) -> *mut u8 {
        self.tptr.as_ptr()
    }

    pub(crate) fn end_offset(&self) -> *mut u8 {
        unsafe { self.tptr.as_ptr().add(self.count as usize) }
    }

    pub(crate) fn offset(&self, index: usize) -> *mut u8 {
        unsafe { self.tptr.as_ptr().add(index) }
    }

    pub(crate) fn len(&self) -> usize {
        self.count as usize
    }
}

impl Drop for StackAllocation {
    fn drop(&mut self) {
        if self.count == 0 {
            return;
        }
        munmap(self.tptr.as_ptr().cast(), self.count as usize);
    }
}
