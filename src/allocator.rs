use core::{
    alloc::{AllocError, Allocator, GlobalAlloc, Layout},
    ptr::NonNull,
};

use crate::{allocate::{init_pool, myfree, mymalloc}, constlock::ConstLazyLock};

#[derive(Default, Clone, Copy, Debug)]
pub struct HeapAllocator;

unsafe impl GlobalAlloc for HeapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        mymalloc(layout.size(), layout.align())
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
        myfree(ptr);
    }
}


unsafe impl Allocator for HeapAllocator {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        unsafe {
            let res_ptr = mymalloc(layout.size(), layout.align());
            if res_ptr.is_null() {
                Err(AllocError)
            } else {
                Ok(NonNull::slice_from_raw_parts(
                    NonNull::new_unchecked(res_ptr),
                    layout.size(),
                ))
            }
        }
    }

    unsafe fn deallocate(&self, ptr: NonNull<u8>, _: Layout) {
       myfree(ptr.as_ptr());
    }
}

// #[global_allocator]
pub(crate) static ALLOCATOR: ConstLazyLock<HeapAllocator> = ConstLazyLock::new(|| {
    init_pool();
    HeapAllocator {}
});
