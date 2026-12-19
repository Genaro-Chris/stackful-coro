use core::{
    alloc::{GlobalAlloc, Layout},
    ptr::NonNull,
};

use crate::allocator::ALLOCATOR;

pub struct Buffer<T> {
    tptr: NonNull<T>,
    count: usize,
}

impl<T> Buffer<T> {
    pub fn new<const N: usize>() -> Self {
        unsafe {

            if N == 0 || core::mem::size_of::<T>() == 0 {
                return Self::new_empty();
            }

            let layout = Layout::array::<T>(N).unwrap();

            Self {
                count: N,
                tptr: NonNull::new_unchecked(ALLOCATOR.alloc(layout).cast()),
            }
        }
    }

    pub fn new_with_len(count: usize) -> Self {
        unsafe {

            if count == 0 {
                return Self::new_empty();
            }

            let layout = Layout::array::<T>(count).unwrap();

            Self {
                count,
                tptr: NonNull::new_unchecked(ALLOCATOR.alloc(layout).cast()),
            }
        }
    }

    pub const fn new_empty() -> Self {
        Self {
            count: 0,
            tptr: NonNull::dangling(),
        }
    }

    pub fn reset(&mut self) {
        for index in 0..self.count {
            unsafe {
                self.tptr.as_ptr().add(index).drop_in_place();
            }
        }
    }
}

impl <T> Default for Buffer<T> {
    fn default() -> Self {
        Buffer::new::<1>()
    }
}

impl<T> Buffer<T> {
    pub fn at(&self, index: usize) -> Option<&T> {
        if index >= self.count {
            return None;
        }

        Some(unsafe { self.tptr.add(index).as_ref() })
    }

    pub fn at_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.count {
            return None;
        }

        Some(unsafe { self.tptr.add(index).as_mut() })
    }

    pub fn start_offset(&self) -> *mut T {
        self.tptr.as_ptr()
    }

    pub fn end_offset(&self) -> *const T {
        unsafe { self.tptr.as_ptr().add(self.count) }
    }

    pub fn end_offset_mut(&self) -> *mut T {
        unsafe { self.tptr.as_ptr().add(self.count) }
    }

    pub fn offset_mut(&self, index: usize) -> *mut T {
        unsafe { self.tptr.as_ptr().add(index) }
    }

    pub fn offset(&self, index: usize) -> *const T {
        unsafe { self.tptr.as_ptr().add(index) }
    }

    pub fn len(&self) -> usize {
        self.count
    }
}


impl<T> Drop for Buffer<T> {
    fn drop(&mut self) {
        if self.count == 0 || core::mem::size_of::<T>() == 0 {
            return;
        }
        unsafe {
            ALLOCATOR.dealloc(self.tptr.as_ptr().cast(), Layout::array::<T>(self.count).unwrap());
        }
    }
}
