use core::{
    marker::PhantomData,
    mem::{MaybeUninit, align_of, size_of},
    ops::{Deref, DerefMut},
    ptr,
};

// Ensure `storage` is aligned to at least `usize` (or `u64`/`u128` as needed)
#[repr(C, align(8))]
pub(crate) struct StackBox<T: ?Sized, const N: usize> {
    ptr: *mut T,
    storage: MaybeUninit<[u8; N]>,
    _marker: PhantomData<T>,
}

impl<T: ?Sized, const N: usize> StackBox<T, N> {
    #[doc(hidden)]
    pub(crate) unsafe fn from_raw_parts<U>(val: U, coerce: fn(*mut U) -> *mut T) -> Self {
        // Compile-time checks to prevent buffer overflows or misaligned reads
        const {
            assert!(
                size_of::<U>() <= N,
                "Concrete type exceeds StackBox capacity"
            );
            assert!(
                align_of::<U>() <= 8,
                "Concrete type alignment exceeds 8 bytes"
            );
        };

        let mut storage = MaybeUninit::<[u8; N]>::uninit();
        let data_ptr = storage.as_mut_ptr() as *mut U;
        unsafe { ptr::write(data_ptr, val) };

        Self {
            ptr: coerce(data_ptr),
            storage,
            _marker: PhantomData,
        }
    }

    pub fn as_ptr(&self) -> *const T {
        let data_addr = self.storage.as_ptr() as *const ();
        self.ptr.with_addr(data_addr as usize)
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        let data_addr = self.storage.as_ptr() as *const ();
        self.ptr.with_addr(data_addr as usize)
    }

    pub fn end_offset(&self) -> *mut T {
        unsafe {
            let data_addr = self.storage.as_ptr().add(N) as *const ();
            self.ptr.with_addr(data_addr as usize)
        }
    }
}

#[macro_export]
macro_rules! stack_box {
    ($val:expr, $cap:expr) => {{
        #[inline]
        fn ___construct<S, T: ?Sized, const N: usize>(
            val: S,
            coerce: fn(*mut S) -> *mut T,
        ) -> $crate::stack_box::StackBox<T, N> {
            unsafe { $crate::stack_box::StackBox::<T, N>::from_raw_parts(val, coerce) }
        }

        ___construct::<_, _, $cap>($val, |p| p)
        
    }};

    ($val:expr) => {{
        #[inline]
        fn ___construct<S, T: ?Sized, const N: usize>(
            val: S,
            coerce: fn(*mut S) -> *mut T,
        ) -> $crate::stack_box::StackBox<T, N> {
            unsafe { $crate::stack_box::StackBox::<T, N>::from_raw_parts(val, coerce) }
        }

        ___construct::<_, _, 1>($val, |p| p)
        
    }};
}

impl<T: ?Sized, const N: usize> Deref for StackBox<T, N> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        let data_addr = self.storage.as_ptr() as *const ();
        let wide_ptr = self.ptr.with_addr(data_addr as usize);
        unsafe { &*wide_ptr }
    }
}

impl<T: ?Sized, const N: usize> DerefMut for StackBox<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let data_addr = self.storage.as_mut_ptr() as *mut ();
        let wide_ptr = self.ptr.with_addr(data_addr as usize);
        unsafe { &mut *wide_ptr }
    }
}

impl<T: ?Sized, const N: usize> Drop for StackBox<T, N> {
    fn drop(&mut self) {
        let data_addr = self.storage.as_mut_ptr() as *mut ();
        let wide_ptr = self.ptr.with_addr(data_addr as usize);
        unsafe { ptr::drop_in_place(wide_ptr) };
    }
}
