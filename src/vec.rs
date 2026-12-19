#![allow(unexpected_cfgs)]

use core::{
    alloc::{Allocator, Layout},
    borrow::{Borrow, BorrowMut},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    iter::FusedIterator,
    marker::PhantomData,
    mem::{ManuallyDrop, MaybeUninit, align_of, size_of},
    ops::{Bound, Deref, DerefMut, Index, IndexMut, RangeBounds},
    ptr::{self, NonNull},
    slice::{self, SliceIndex},
};

#[cfg(feature = "std")]
extern crate std;

/// Default allocator used by [`Vec`] when no custom allocator type is specified.
///
/// Uses `std::alloc::Global` when the `std` feature is enabled, and falls back
/// to [`crate::allocator::HeapAllocator`] in `no_std` mode.
#[cfg(feature = "std")]
pub type DefaultAllocator = std::alloc::Global;

/// Default allocator used by [`Vec`] when no custom allocator type is specified.
///
/// Uses `std::alloc::Global` when the `std` feature is enabled, and falls back
/// to [`crate::allocator::HeapAllocator`] in `no_std` mode.
#[cfg(not(feature = "std"))]
pub type DefaultAllocator = crate::allocator::HeapAllocator;

#[cfg(feature = "std")]
#[inline(always)]
const fn default_allocator() -> DefaultAllocator {
    std::alloc::Global
}

#[cfg(not(feature = "std"))]
#[inline(always)]
const fn default_allocator() -> DefaultAllocator {
    crate::allocator::HeapAllocator
}

/// Error returned by fallible reservation methods such as [`Vec::try_reserve`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TryReserveError {
    /// Requested capacity exceeds `isize::MAX` bytes or overflows `usize`.
    CapacityOverflow,
    /// Underlying allocator failed to satisfy the layout request.
    AllocError { layout: Layout },
}

/// A contiguous, growable array type parameterized over an [`Allocator`],
/// falling back to [`crate::allocator::HeapAllocator`] in `no_std` mode.
pub struct Vec<T, A: Allocator = DefaultAllocator> {
    ptr: NonNull<T>,
    cap: usize,
    len: usize,
    alloc: A,
}

unsafe impl<T: Send, A: Allocator + Send> Send for Vec<T, A> {}
unsafe impl<T: Sync, A: Allocator + Sync> Sync for Vec<T, A> {}

struct SetLenOnDrop<'a> {
    len: &'a mut usize,
    local_len: usize,
}

impl Drop for SetLenOnDrop<'_> {
    #[inline]
    fn drop(&mut self) {
        *self.len = self.local_len;
    }
}

#[inline(always)]
const fn is_zst<T>() -> bool {
    size_of::<T>() == 0
}

#[inline(always)]
const fn initial_non_zst_cap<T>() -> usize {
    let elem_size = size_of::<T>();
    if elem_size == 1 {
        8
    } else if elem_size <= 1024 {
        4
    } else {
        1
    }
}

#[cold]
#[inline(never)]
fn capacity_overflow() -> ! {
    panic!("Vec capacity overflow")
}

#[cold]
#[inline(never)]
fn alloc_failed(layout: Layout) -> ! {
    panic!(
        "Vec memory allocation of {} bytes (align {}) failed",
        layout.size(),
        layout.align()
    )
}

#[cold]
#[inline(never)]
fn index_out_of_bounds(index: usize, len: usize) -> ! {
    panic!("index out of bounds: the len is {len} but the index is {index}")
}

#[inline]
fn handle_reserve_error(err: TryReserveError) -> ! {
    match err {
        TryReserveError::CapacityOverflow => capacity_overflow(),
        TryReserveError::AllocError { layout } => alloc_failed(layout),
    }
}

impl<T> Vec<T, DefaultAllocator> {
    /// Constructs a new, empty `Vec<T>` without allocating.
    #[inline]
    pub const fn new() -> Self {
        Self::new_in(default_allocator())
    }

    /// Constructs a new, empty `Vec<T>` with at least the specified capacity.
    #[inline]
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_in(capacity, default_allocator())
    }

    /// Creates a `Vec<T>` directly from raw components in the default allocator.
    ///
    /// # Safety
    /// - `ptr` must have been allocated using the default allocator with capacity `capacity` for `T`
    ///   (or be dangling if `capacity == 0` or `size_of::<T>() == 0`).
    /// - `length <= capacity` and the first `length` elements must be properly initialized.
    #[inline]
    pub unsafe fn from_raw_parts(ptr: *mut T, length: usize, capacity: usize) -> Self {
        unsafe { Self::from_raw_parts_in(ptr, length, capacity, default_allocator()) }
    }

    /// Creates a `Vec<T>` containing `n` clones of `elem`.
    pub fn from_elem(elem: T, n: usize) -> Self
    where
        T: Clone,
    {
        Self::from_elem_in(elem, n, default_allocator())
    }

    /// Creates a `Vec<T>` from a fixed-size array with a single allocation and copy.
    pub fn from_array<const N: usize>(arr: [T; N]) -> Self {
        Self::from_array_in(arr, default_allocator())
    }
}

impl<T, A: Allocator> Vec<T, A> {
    /// Constructs a new, empty `Vec<T, A>` in the provided allocator without allocating.
    #[inline]
    pub const fn new_in(alloc: A) -> Self {
        Self {
            ptr: NonNull::dangling(),
            cap: const { if is_zst::<T>() { usize::MAX } else { 0 } },
            len: 0,
            alloc,
        }
    }

    /// Constructs a new, empty `Vec<T, A>` with at least the specified capacity.
    #[inline]
    pub fn with_capacity_in(capacity: usize, alloc: A) -> Self {
        match Self::try_with_capacity_in(capacity, alloc) {
            Ok(vec) => vec,
            Err(err) => handle_reserve_error(err),
        }
    }

    /// Attempts to construct a new, empty `Vec<T, A>` with at least `capacity` slots.
    pub fn try_with_capacity_in(capacity: usize, alloc: A) -> Result<Self, TryReserveError> {
        if is_zst::<T>() || capacity == 0 {
            return Ok(Self::new_in(alloc));
        }

        let layout = Layout::array::<T>(capacity).map_err(|_| TryReserveError::CapacityOverflow)?;
        let ptr = alloc
            .allocate(layout)
            .map_err(|_| TryReserveError::AllocError { layout })?;

        Ok(Self {
            ptr: ptr.cast(),
            cap: capacity,
            len: 0,
            alloc,
        })
    }

    /// Creates a `Vec<T, A>` containing `n` clones of `elem` in `alloc`.
    pub fn from_elem_in(elem: T, n: usize, alloc: A) -> Self
    where
        T: Clone,
    {
        let mut v = Self::with_capacity_in(n, alloc);
        if n > 0 {
            let mut guard = SetLenOnDrop {
                len: &mut v.len,
                local_len: 0,
            };
            let dst = v.ptr.as_ptr();
            for i in 0..n - 1 {
                unsafe {
                    dst.add(i).write(elem.clone());
                }
                guard.local_len += 1;
            }
            unsafe {
                dst.add(n - 1).write(elem);
            }
            guard.local_len += 1;
        }
        v
    }

    /// Creates a `Vec<T, A>` from a fixed-size array in `alloc` with a single allocation and copy.
    pub fn from_array_in<const N: usize>(arr: [T; N], alloc: A) -> Self {
        let mut vec = Self::with_capacity_in(N, alloc);
        if N > 0 {
            let arr = ManuallyDrop::new(arr);
            unsafe {
                ptr::copy_nonoverlapping(arr.as_ptr(), vec.as_mut_ptr(), N);
                vec.set_len(N);
            }
        }
        vec
    }

    /// Creates a `Vec<T, A>` from raw parts.
    ///
    /// # Safety
    /// - `ptr` must be non-null and allocated via `alloc` with layout `Layout::array::<T>(capacity)`
    ///   (or dangling when `capacity == 0` or `T` is zero-sized).
    /// - `length <= capacity` and the first `length` values must be initialized.
    #[inline]
    pub const unsafe fn from_raw_parts_in(
        ptr: *mut T,
        length: usize,
        capacity: usize,
        alloc: A,
    ) -> Self {
        Self {
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            cap: capacity,
            len: length,
            alloc,
        }
    }

    /// Decomposes a `Vec<T, A>` into its raw pointer, length, capacity, and allocator
    /// without running the vector's destructor.
    #[inline]
    pub fn into_raw_parts_with_alloc(self) -> (*mut T, usize, usize, A) {
        let me = ManuallyDrop::new(self);
        let alloc = unsafe { ptr::read(&me.alloc) };
        (me.ptr.as_ptr(), me.len, me.cap, alloc)
    }

    /// Returns the number of elements the vector can hold without reallocating.
    #[inline(always)]
    pub const fn capacity(&self) -> usize {
        self.cap
    }

    /// Returns the number of elements in the vector.
    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the vector contains no elements.
    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns a reference to the underlying allocator.
    #[inline(always)]
    pub const fn allocator(&self) -> &A {
        &self.alloc
    }

    /// Returns a raw pointer to the vector's buffer.
    #[inline(always)]
    pub const fn as_ptr(&self) -> *const T {
        self.ptr.as_ptr()
    }

    /// Returns an unsafe mutable pointer to the vector's buffer.
    #[inline(always)]
    pub const fn as_mut_ptr(&mut self) -> *mut T {
        self.ptr.as_ptr()
    }

    /// Extracts a slice containing the entire vector.
    #[inline(always)]
    pub const fn as_slice(&self) -> &[T] {
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// Extracts a mutable slice of the entire vector.
    #[inline(always)]
    pub const fn as_mut_slice(&mut self) -> &mut [T] {
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }

    /// Returns the remaining spare capacity of the vector as a slice of `MaybeUninit<T>`.
    #[inline]
    pub fn spare_capacity_mut(&mut self) -> &mut [MaybeUninit<T>] {
        unsafe {
            slice::from_raw_parts_mut(
                self.ptr.as_ptr().add(self.len).cast::<MaybeUninit<T>>(),
                self.cap - self.len,
            )
        }
    }

    /// Forces the length of the vector to `new_len`.
    ///
    /// # Safety
    /// - `new_len` must be less than or equal to `self.capacity()`.
    /// - All elements in `0..new_len` must be initialized.
    #[inline]
    pub unsafe fn set_len(&mut self, new_len: usize) {
        debug_assert!(new_len <= self.cap);
        self.len = new_len;
    }

    /// Reserves capacity for at least `additional` more elements to be inserted.
    #[inline]
    pub fn reserve(&mut self, additional: usize) {
        if additional > self.cap - self.len
            && let Err(err) = self.try_reserve_impl(additional, false)
        {
            handle_reserve_error(err);
        }
    }

    /// Reserves the minimum capacity for at least `additional` more elements.
    #[inline]
    pub fn reserve_exact(&mut self, additional: usize) {
        if additional > self.cap - self.len
            && let Err(err) = self.try_reserve_impl(additional, true)
        {
            handle_reserve_error(err);
        }
    }

    /// Tries to reserve capacity for at least `additional` more elements.
    #[inline]
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), TryReserveError> {
        if additional <= self.cap - self.len {
            return Ok(());
        }
        self.try_reserve_impl(additional, false)
    }

    /// Tries to reserve the exact minimum capacity for `additional` more elements.
    #[inline]
    pub fn try_reserve_exact(&mut self, additional: usize) -> Result<(), TryReserveError> {
        if additional <= self.cap - self.len {
            return Ok(());
        }
        self.try_reserve_impl(additional, true)
    }

    #[cold]
    #[inline(never)]
    fn grow_one(&mut self) {
        if let Err(err) = self.try_reserve_impl(1, false) {
            handle_reserve_error(err);
        }
    }

    #[cold]
    #[inline(never)]
    fn try_reserve_impl(&mut self, additional: usize, exact: bool) -> Result<(), TryReserveError> {
        if is_zst::<T>() {
            return Err(TryReserveError::CapacityOverflow);
        }

        let required_cap = self
            .len
            .checked_add(additional)
            .ok_or(TryReserveError::CapacityOverflow)?;

        let (new_cap, new_layout) = if exact {
            let layout =
                Layout::array::<T>(required_cap).map_err(|_| TryReserveError::CapacityOverflow)?;
            (required_cap, layout)
        } else {
            let doubled = self.cap.saturating_mul(2);
            let candidate = doubled.max(required_cap).max(initial_non_zst_cap::<T>());
            match Layout::array::<T>(candidate) {
                Ok(layout) => (candidate, layout),
                Err(_) => {
                    let layout = Layout::array::<T>(required_cap)
                        .map_err(|_| TryReserveError::CapacityOverflow)?;
                    (required_cap, layout)
                }
            }
        };

        let new_ptr = if self.cap == 0 {
            self.alloc
                .allocate(new_layout)
                .map_err(|_| TryReserveError::AllocError { layout: new_layout })?
        } else {
            let old_layout = unsafe {
                Layout::from_size_align_unchecked(self.cap * size_of::<T>(), align_of::<T>())
            };
            unsafe { self.alloc.grow(self.ptr.cast(), old_layout, new_layout) }
                .map_err(|_| TryReserveError::AllocError { layout: new_layout })?
        };

        self.ptr = new_ptr.cast();
        self.cap = new_cap;
        Ok(())
    }

    /// Shrinks the capacity of the vector as much as possible.
    #[inline]
    pub fn shrink_to_fit(&mut self) {
        self.shrink_to(0);
    }

    /// Shrinks the capacity of the vector with a lower bound.
    pub fn shrink_to(&mut self, min_capacity: usize) {
        if is_zst::<T>() {
            return;
        }
        let target_cap = min_capacity.max(self.len);
        if target_cap >= self.cap {
            return;
        }

        let old_layout = unsafe {
            Layout::from_size_align_unchecked(self.cap * size_of::<T>(), align_of::<T>())
        };

        if target_cap == 0 {
            unsafe {
                self.alloc.deallocate(self.ptr.cast(), old_layout);
            }
            self.ptr = NonNull::dangling();
            self.cap = 0;
            return;
        }

        let new_layout = unsafe {
            Layout::from_size_align_unchecked(target_cap * size_of::<T>(), align_of::<T>())
        };
        if let Ok(new_ptr) = unsafe { self.alloc.shrink(self.ptr.cast(), old_layout, new_layout) } {
            self.ptr = new_ptr.cast();
            self.cap = target_cap;
        }
    }

    /// Appends an element to the back of the vector.
    #[inline]
    pub fn push(&mut self, value: T) {
        if self.len == self.cap {
            self.grow_one();
        }
        unsafe {
            ptr::write(self.ptr.as_ptr().add(self.len), value);
        }
        self.len += 1;
    }

    /// Appends an element if there is spare capacity, returning `Err(value)` otherwise.
    #[inline]
    pub fn push_within_capacity(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap {
            return Err(value);
        }
        unsafe {
            ptr::write(self.ptr.as_ptr().add(self.len), value);
        }
        self.len += 1;
        Ok(())
    }

    /// Attempts to append an element, growing if necessary and returning `Err(value)` on OOM.
    #[inline]
    pub fn try_push(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap && self.try_reserve_impl(1, false).is_err() {
            return Err(value);
        }
        unsafe {
            ptr::write(self.ptr.as_ptr().add(self.len), value);
        }
        self.len += 1;
        Ok(())
    }

    /// Removes the last element from the vector and returns it, or `None` if empty.
    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        Some(unsafe { ptr::read(self.ptr.as_ptr().add(self.len)) })
    }

    /// Removes and returns the last element if `predicate` returns `true`.
    #[inline]
    pub fn pop_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        let last = self.last_mut()?;
        if predicate(last) {
            self.pop()
        } else {
            None
        }
    }

    /// Inserts an element at `index`, shifting all elements after it to the right.
    pub fn insert(&mut self, index: usize, element: T) {
        let len = self.len;
        if index > len {
            index_out_of_bounds(index, len);
        }
        if len == self.cap {
            self.grow_one();
        }
        unsafe {
            let p = self.ptr.as_ptr().add(index);
            if index < len {
                ptr::copy(p, p.add(1), len - index);
            }
            ptr::write(p, element);
            self.len = len + 1;
        }
    }

    /// Removes and returns the element at `index`, shifting all elements after it to the left.
    pub fn remove(&mut self, index: usize) -> T {
        let len = self.len;
        if index >= len {
            index_out_of_bounds(index, len);
        }
        unsafe {
            let p = self.ptr.as_ptr().add(index);
            let ret = ptr::read(p);
            ptr::copy(p.add(1), p, len - index - 1);
            self.len = len - 1;
            ret
        }
    }

    /// Removes an element from the vector and returns it in `O(1)` time by swapping it
    /// with the last element.
    #[inline]
    pub fn swap_remove(&mut self, index: usize) -> T {
        let len = self.len;
        if index >= len {
            index_out_of_bounds(index, len);
        }
        unsafe {
            let base = self.ptr.as_ptr();
            let value = ptr::read(base.add(index));
            ptr::copy(base.add(len - 1), base.add(index), 1);
            self.len = len - 1;
            value
        }
    }

    /// Shortens the vector, keeping the first `len` elements and dropping the rest.
    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        let drop_len = self.len - len;
        unsafe {
            let s = ptr::slice_from_raw_parts_mut(self.ptr.as_ptr().add(len), drop_len);
            self.len = len;
            ptr::drop_in_place(s);
        }
    }

    /// Clears the vector, removing and dropping all values without freeing capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.truncate(0);
    }

    /// Clones and appends all elements in a slice to the `Vec`.
    pub fn extend_from_slice(&mut self, other: &[T])
    where
        T: Clone,
    {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len());
        let local_len = self.len;
        let mut guard = SetLenOnDrop {
            len: &mut self.len,
            local_len,
        };
        let dst = self.ptr.as_ptr();
        for item in other {
            unsafe {
                dst.add(guard.local_len).write(item.clone());
            }
            guard.local_len += 1;
        }
    }

    /// Copies all `Copy` elements from `other` into `self` with a single `memcpy`.
    #[inline]
    pub fn push_slice(&mut self, other: &[T])
    where
        T: Copy,
    {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len());
        unsafe {
            ptr::copy_nonoverlapping(other.as_ptr(), self.ptr.as_ptr().add(self.len), other.len());
        }
        self.len += other.len();
    }

    /// Moves all the elements of `other` into `self`, leaving `other` empty.
    pub fn append<A2: Allocator>(&mut self, other: &mut Vec<T, A2>) {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len);
        unsafe {
            ptr::copy_nonoverlapping(other.as_ptr(), self.ptr.as_ptr().add(self.len), other.len);
        }
        self.len += other.len;
        other.len = 0;
    }

    /// Resizes the vector in-place so that `len` is equal to `new_len`.
    pub fn resize(&mut self, new_len: usize, value: T)
    where
        T: Clone,
    {
        let len = self.len;
        if new_len <= len {
            self.truncate(new_len);
            return;
        }
        let add = new_len - len;
        self.reserve(add);
        let mut guard = SetLenOnDrop {
            len: &mut self.len,
            local_len: len,
        };
        let dst = self.ptr.as_ptr();
        for _ in 0..add - 1 {
            unsafe {
                dst.add(guard.local_len).write(value.clone());
            }
            guard.local_len += 1;
        }
        unsafe {
            dst.add(guard.local_len).write(value);
        }
        guard.local_len += 1;
    }

    /// Resizes the vector in-place so that `len` is equal to `new_len`,
    /// generating new elements via `f`.
    pub fn resize_with<F>(&mut self, new_len: usize, mut f: F)
    where
        F: FnMut() -> T,
    {
        let len = self.len;
        if new_len <= len {
            self.truncate(new_len);
            return;
        }
        let add = new_len - len;
        self.reserve(add);
        let mut guard = SetLenOnDrop {
            len: &mut self.len,
            local_len: len,
        };
        let dst = self.ptr.as_ptr();
        for _ in 0..add {
            unsafe {
                dst.add(guard.local_len).write(f());
            }
            guard.local_len += 1;
        }
    }

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.retain_mut(|elem| f(elem));
    }

    /// Retains only the elements specified by the mutable predicate.
    pub fn retain_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut T) -> bool,
    {
        struct BackshiftOnDrop<'a, T, A: Allocator> {
            v: &'a mut Vec<T, A>,
            processed_len: usize,
            deleted_cnt: usize,
            original_len: usize,
        }

        impl<T, A: Allocator> Drop for BackshiftOnDrop<'_, T, A> {
            fn drop(&mut self) {
                if self.deleted_cnt > 0 {
                    unsafe {
                        let base = self.v.ptr.as_ptr();
                        ptr::copy(
                            base.add(self.processed_len),
                            base.add(self.processed_len - self.deleted_cnt),
                            self.original_len - self.processed_len,
                        );
                    }
                }
                self.v.len = self.original_len - self.deleted_cnt;
            }
        }

        let original_len = self.len;
        let mut g = BackshiftOnDrop {
            v: self,
            processed_len: 0,
            deleted_cnt: 0,
            original_len,
        };

        // Fast prefix scan until the first element is rejected.
        while g.processed_len < original_len {
            let keep = unsafe { f(&mut *g.v.ptr.as_ptr().add(g.processed_len)) };
            if !keep {
                break;
            }
            g.processed_len += 1;
        }

        while g.processed_len < original_len {
            let cur = unsafe { &mut *g.v.ptr.as_ptr().add(g.processed_len) };
            if !f(cur) {
                g.processed_len += 1;
                g.deleted_cnt += 1;
                unsafe {
                    ptr::drop_in_place(cur);
                }
            } else {
                if g.deleted_cnt > 0 {
                    unsafe {
                        let base = g.v.ptr.as_ptr();
                        let src = base.add(g.processed_len);
                        let dst = base.add(g.processed_len - g.deleted_cnt);
                        ptr::copy_nonoverlapping(src, dst, 1);
                    }
                }
                g.processed_len += 1;
            }
        }
    }

    /// Removes consecutive repeated elements in the vector according to `PartialEq`.
    #[inline]
    pub fn dedup(&mut self)
    where
        T: PartialEq,
    {
        self.dedup_by(|a, b| a == b);
    }

    /// Removes all but the first of consecutive elements that resolve to the same key.
    #[inline]
    pub fn dedup_by_key<F, K>(&mut self, mut key: F)
    where
        F: FnMut(&mut T) -> K,
        K: PartialEq,
    {
        self.dedup_by(|a, b| key(a) == key(b));
    }

    /// Removes all but the first of consecutive elements that satisfy `same_bucket`.
    pub fn dedup_by<F>(&mut self, mut same_bucket: F)
    where
        F: FnMut(&mut T, &mut T) -> bool,
    {
        let len = self.len;
        if len <= 1 {
            return;
        }

        struct FillGapOnDrop<'a, T, A: Allocator> {
            read: usize,
            write: usize,
            len: usize,
            v: &'a mut Vec<T, A>,
        }

        impl<T, A: Allocator> Drop for FillGapOnDrop<'_, T, A> {
            fn drop(&mut self) {
                if self.write != self.read {
                    unsafe {
                        let base = self.v.ptr.as_ptr();
                        ptr::copy(
                            base.add(self.read),
                            base.add(self.write),
                            self.len - self.read,
                        );
                    }
                }
                self.v.len = self.write + (self.len - self.read);
            }
        }

        let mut g = FillGapOnDrop {
            read: 1,
            write: 1,
            len,
            v: self,
        };

        while g.read < len {
            unsafe {
                let base = g.v.ptr.as_ptr();
                let prev = &mut *base.add(g.write - 1);
                let cur = &mut *base.add(g.read);
                if same_bucket(cur, prev) {
                    g.read += 1;
                    ptr::drop_in_place(cur);
                } else {
                    if g.read != g.write {
                        ptr::copy_nonoverlapping(base.add(g.read), base.add(g.write), 1);
                    }
                    g.write += 1;
                    g.read += 1;
                }
            }
        }
    }

    /// Splits the collection into two at `at`, returning a newly allocated `Vec`
    /// containing `[at, len)`.
    pub fn split_off(&mut self, at: usize) -> Self
    where
        A: Clone,
    {
        if at > self.len {
            index_out_of_bounds(at, self.len);
        }
        let other_len = self.len - at;
        let mut other = Self::with_capacity_in(other_len, self.alloc.clone());
        if other_len > 0 {
            unsafe {
                ptr::copy_nonoverlapping(self.ptr.as_ptr().add(at), other.ptr.as_ptr(), other_len);
                other.len = other_len;
                self.len = at;
            }
        }
        other
    }

    /// Removes the specified range from the vector in bulk, returning all removed
    /// elements as an iterator.
    pub fn drain<R>(&mut self, range: R) -> Drain<'_, T, A>
    where
        R: RangeBounds<usize>,
    {
        let len = self.len;
        let start = match range.start_bound() {
            Bound::Included(&s) => s,
            Bound::Excluded(&s) => s.checked_add(1).unwrap_or_else(|| capacity_overflow()),
            Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            Bound::Included(&e) => e.checked_add(1).unwrap_or_else(|| capacity_overflow()),
            Bound::Excluded(&e) => e,
            Bound::Unbounded => len,
        };

        if start > end || end > len {
            panic!("drain range {start}..{end} out of bounds for len {len}");
        }

        // Leak-safe: if `Drain` is leaked via `mem::forget`, only `0..start` stays accessible.
        self.len = start;

        Drain {
            vec: NonNull::from(self),
            start,
            idx: start,
            end,
            tail_start: end,
            tail_len: len - end,
            _marker: PhantomData,
        }
    }

    /// Consumes and leaks the `Vec`, returning a mutable reference to the contents.
    #[inline]
    pub fn leak<'a>(self) -> &'a mut [T]
    where
        A: 'a,
    {
        let mut me = ManuallyDrop::new(self);
        unsafe { slice::from_raw_parts_mut(me.as_mut_ptr(), me.len) }
    }
}

impl<T, A: Allocator> Drop for Vec<T, A> {
    fn drop(&mut self) {
        struct DeallocGuard<'a, T, A: Allocator>(&'a mut Vec<T, A>);

        impl<T, A: Allocator> Drop for DeallocGuard<'_, T, A> {
            fn drop(&mut self) {
                if !is_zst::<T>() && self.0.cap != 0 {
                    let layout = unsafe {
                        Layout::from_size_align_unchecked(
                            self.0.cap * size_of::<T>(),
                            align_of::<T>(),
                        )
                    };
                    unsafe {
                        self.0.alloc.deallocate(self.0.ptr.cast(), layout);
                    }
                }
            }
        }

        let len = self.len;
        self.len = 0;
        let guard = DeallocGuard(self);
        if len > 0 {
            unsafe {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(guard.0.ptr.as_ptr(), len));
            }
        }
    }
}

impl<T, A: Allocator + Default> Default for Vec<T, A> {
    #[inline]
    fn default() -> Self {
        Self::new_in(A::default())
    }
}

impl<T: Clone, A: Allocator + Clone> Clone for Vec<T, A> {
    fn clone(&self) -> Self {
        let mut new_vec = Self::with_capacity_in(self.len, self.alloc.clone());
        if !self.is_empty() {
            let mut guard = SetLenOnDrop {
                len: &mut new_vec.len,
                local_len: 0,
            };
            let dst = new_vec.ptr.as_ptr();
            for item in self.as_slice() {
                unsafe {
                    dst.add(guard.local_len).write(item.clone());
                }
                guard.local_len += 1;
            }
        }
        new_vec
    }
}

impl<T, A: Allocator> Deref for Vec<T, A> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<T, A: Allocator> DerefMut for Vec<T, A> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.as_mut_slice()
    }
}

impl<T, A: Allocator> AsRef<[T]> for Vec<T, A> {
    #[inline(always)]
    fn as_ref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T, A: Allocator> AsMut<[T]> for Vec<T, A> {
    #[inline(always)]
    fn as_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

impl<T, A: Allocator> Borrow<[T]> for Vec<T, A> {
    #[inline(always)]
    fn borrow(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T, A: Allocator> BorrowMut<[T]> for Vec<T, A> {
    #[inline(always)]
    fn borrow_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

impl<T, I: SliceIndex<[T]>, A: Allocator> Index<I> for Vec<T, A> {
    type Output = I::Output;

    #[inline(always)]
    fn index(&self, index: I) -> &Self::Output {
        Index::index(self.as_slice(), index)
    }
}

impl<T, I: SliceIndex<[T]>, A: Allocator> IndexMut<I> for Vec<T, A> {
    #[inline(always)]
    fn index_mut(&mut self, index: I) -> &mut Self::Output {
        IndexMut::index_mut(self.as_mut_slice(), index)
    }
}

impl<T: PartialEq, U: PartialEq, A1: Allocator, A2: Allocator> PartialEq<Vec<U, A2>>
    for Vec<T, A1>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &Vec<U, A2>) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: PartialEq, A: Allocator> PartialEq<[T]> for Vec<T, A> {
    #[inline]
    fn eq(&self, other: &[T]) -> bool {
        self.as_slice() == other
    }
}

impl<T: PartialEq, A: Allocator, const N: usize> PartialEq<[T; N]> for Vec<T, A> {
    #[inline]
    fn eq(&self, other: &[T; N]) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Eq, A: Allocator> Eq for Vec<T, A> {}

impl<T: PartialOrd, A1: Allocator, A2: Allocator> PartialOrd<Vec<T, A2>> for Vec<T, A1> {
    #[inline]
    fn partial_cmp(&self, other: &Vec<T, A2>) -> Option<Ordering> {
        self.as_slice().partial_cmp(other.as_slice())
    }
}

impl<T: Ord, A: Allocator> Ord for Vec<T, A> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl<T: Hash, A: Allocator> Hash for Vec<T, A> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl<T: fmt::Debug, A: Allocator> fmt::Debug for Vec<T, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_slice(), f)
    }
}

impl<T, A: Allocator> Extend<T> for Vec<T, A> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        if lower > 0 {
            self.reserve(lower);
        }
        for item in iter {
            self.push(item);
        }
    }
}

impl<'a, T: Copy + 'a, A: Allocator> Extend<&'a T> for Vec<T, A> {
    fn extend<I: IntoIterator<Item = &'a T>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        if lower > 0 {
            self.reserve(lower);
        }
        for &item in iter {
            self.push(item);
        }
    }
}

impl<T, A: Allocator + Default> FromIterator<T> for Vec<T, A> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut vec = Self::with_capacity_in(lower, A::default());
        for item in iter {
            vec.push(item);
        }
        vec
    }
}

impl<T: Clone, A: Allocator + Default> From<&[T]> for Vec<T, A> {
    fn from(slice: &[T]) -> Self {
        let mut vec = Self::with_capacity_in(slice.len(), A::default());
        vec.extend_from_slice(slice);
        vec
    }
}

impl<T: Clone, A: Allocator + Default> From<&mut [T]> for Vec<T, A> {
    fn from(slice: &mut [T]) -> Self {
        Self::from(&*slice)
    }
}

impl<T, A: Allocator + Default, const N: usize> From<[T; N]> for Vec<T, A> {
    fn from(arr: [T; N]) -> Self {
        Self::from_array_in(arr, A::default())
    }
}

/// An owning iterator that moves elements out of a [`Vec`].
pub struct IntoIter<T, A: Allocator = DefaultAllocator> {
    buf: NonNull<T>,
    cap: usize,
    start: usize,
    end: usize,
    alloc: ManuallyDrop<A>,
}

unsafe impl<T: Send, A: Allocator + Send> Send for IntoIter<T, A> {}
unsafe impl<T: Sync, A: Allocator + Sync> Sync for IntoIter<T, A> {}

impl<T, A: Allocator> IntoIter<T, A> {
    /// Returns the remaining items of this iterator as a slice.
    #[inline]
    pub fn as_slice(&self) -> &[T] {
        unsafe { slice::from_raw_parts(self.buf.as_ptr().add(self.start), self.end - self.start) }
    }

    /// Returns the remaining items of this iterator as a mutable slice.
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        unsafe {
            slice::from_raw_parts_mut(self.buf.as_ptr().add(self.start), self.end - self.start)
        }
    }
}

impl<T, A: Allocator> Iterator for IntoIter<T, A> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.start == self.end {
            return None;
        }
        let val = unsafe { ptr::read(self.buf.as_ptr().add(self.start)) };
        self.start += 1;
        Some(val)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.end - self.start;
        (rem, Some(rem))
    }
}

impl<T, A: Allocator> DoubleEndedIterator for IntoIter<T, A> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.start == self.end {
            return None;
        }
        self.end -= 1;
        Some(unsafe { ptr::read(self.buf.as_ptr().add(self.end)) })
    }
}

impl<T, A: Allocator> ExactSizeIterator for IntoIter<T, A> {
    #[inline]
    fn len(&self) -> usize {
        self.end - self.start
    }
}

impl<T, A: Allocator> FusedIterator for IntoIter<T, A> {}

impl<T: fmt::Debug, A: Allocator> fmt::Debug for IntoIter<T, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter").field(&self.as_slice()).finish()
    }
}

impl<T, A: Allocator> Drop for IntoIter<T, A> {
    fn drop(&mut self) {
        struct DeallocGuard<'a, T, A: Allocator>(&'a mut IntoIter<T, A>);

        impl<T, A: Allocator> Drop for DeallocGuard<'_, T, A> {
            fn drop(&mut self) {
                if !is_zst::<T>() && self.0.cap != 0 {
                    let layout = unsafe {
                        Layout::from_size_align_unchecked(
                            self.0.cap * size_of::<T>(),
                            align_of::<T>(),
                        )
                    };
                    unsafe {
                        self.0.alloc.deallocate(self.0.buf.cast(), layout);
                    }
                }
                unsafe {
                    ManuallyDrop::drop(&mut self.0.alloc);
                }
            }
        }

        let rem = self.end - self.start;
        let start = self.start;
        self.start = self.end;
        let guard = DeallocGuard(self);
        if rem > 0 {
            unsafe {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                    guard.0.buf.as_ptr().add(start),
                    rem,
                ));
            }
        }
    }
}

impl<T, A: Allocator> IntoIterator for Vec<T, A> {
    type Item = T;
    type IntoIter = IntoIter<T, A>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        let (ptr, len, cap, alloc) = self.into_raw_parts_with_alloc();
        IntoIter {
            buf: unsafe { NonNull::new_unchecked(ptr) },
            cap,
            start: 0,
            end: len,
            alloc: ManuallyDrop::new(alloc),
        }
    }
}

impl<'a, T, A: Allocator> IntoIterator for &'a Vec<T, A> {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a, T, A: Allocator> IntoIterator for &'a mut Vec<T, A> {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}

/// A draining iterator for [`Vec`].
pub struct Drain<'a, T: 'a, A: Allocator = DefaultAllocator> {
    vec: NonNull<Vec<T, A>>,
    start: usize,
    idx: usize,
    end: usize,
    tail_start: usize,
    tail_len: usize,
    _marker: PhantomData<&'a mut Vec<T, A>>,
}

unsafe impl<T: Send, A: Allocator + Send> Send for Drain<'_, T, A> {}
unsafe impl<T: Sync, A: Allocator + Sync> Sync for Drain<'_, T, A> {}

impl<T, A: Allocator> Iterator for Drain<'_, T, A> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.idx == self.end {
            return None;
        }
        let val = unsafe { ptr::read(self.vec.as_ref().ptr.as_ptr().add(self.idx)) };
        self.idx += 1;
        Some(val)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.end - self.idx;
        (rem, Some(rem))
    }
}

impl<T, A: Allocator> DoubleEndedIterator for Drain<'_, T, A> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.idx == self.end {
            return None;
        }
        self.end -= 1;
        Some(unsafe { ptr::read(self.vec.as_ref().ptr.as_ptr().add(self.end)) })
    }
}

impl<T, A: Allocator> ExactSizeIterator for Drain<'_, T, A> {
    #[inline]
    fn len(&self) -> usize {
        self.end - self.idx
    }
}

impl<T, A: Allocator> FusedIterator for Drain<'_, T, A> {}

impl<T, A: Allocator> Drop for Drain<'_, T, A> {
    fn drop(&mut self) {
        struct DropGuard<'r, 'a, T, A: Allocator>(&'r mut Drain<'a, T, A>);

        impl<T, A: Allocator> Drop for DropGuard<'_, '_, T, A> {
            fn drop(&mut self) {
                if self.0.tail_len > 0 {
                    unsafe {
                        let v = self.0.vec.as_mut();
                        let base = v.ptr.as_ptr();
                        ptr::copy(
                            base.add(self.0.tail_start),
                            base.add(self.0.start),
                            self.0.tail_len,
                        );
                        v.len = self.0.start + self.0.tail_len;
                    }
                }
            }
        }

        let rem = self.end - self.idx;
        let drop_start = self.idx;
        self.idx = self.end;
        let guard = DropGuard(self);
        if rem > 0 {
            unsafe {
                let base = guard.0.vec.as_ref().ptr.as_ptr();
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base.add(drop_start), rem));
            }
        }
    }
}

/// Creates a [`Vec`] containing the arguments, mirroring `vec!`.
#[macro_export]
macro_rules! bvec {
    () => {
        $crate::bvec::Vec::new()
    };
    ($elem:expr; $n:expr) => {
        $crate::bvec::Vec::from_elem($elem, $n)
    };
    ($($x:expr),+ $(,)?) => {
        $crate::bvec::Vec::from_array([$($x),+])
    };
}

#[cfg(test)]
mod tests {
    use core::{
        alloc::{AllocError, Allocator, Layout},
        cell::Cell,
        ptr::NonNull,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use crate::allocator::ALLOCATOR;

use super::*;

    struct BumpAlloc {
        buf: core::cell::UnsafeCell<[u8; 4096]>,
        offset: Cell<usize>,
        alloc_count: Cell<usize>,
        dealloc_count: Cell<usize>,
        fail_after: Cell<usize>,
    }

    impl BumpAlloc {
        const fn new(fail_after: usize) -> Self {
            Self {
                buf: core::cell::UnsafeCell::new([0u8; 4096]),
                offset: Cell::new(0),
                alloc_count: Cell::new(0),
                dealloc_count: Cell::new(0),
                fail_after: Cell::new(fail_after),
            }
        }
    }

    unsafe impl Allocator for &BumpAlloc {
        fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
            if self.alloc_count.get() >= self.fail_after.get() {
                return Err(AllocError);
            }
            let align = layout.align().max(1);
            let cur = self.offset.get();
            let base_ptr = self.buf.get() as *mut u8;
            let align_off = unsafe { base_ptr.add(cur) }.align_offset(align);
            let start = cur + align_off;
            let new_off = start + layout.size();
            if new_off > 4096 {
                return Err(AllocError);
            }
            self.offset.set(new_off);
            self.alloc_count.set(self.alloc_count.get() + 1);
            let ptr = unsafe { NonNull::new_unchecked(base_ptr.add(start)) };
            Ok(NonNull::slice_from_raw_parts(ptr, layout.size()))
        }

        unsafe fn deallocate(&self, _ptr: NonNull<u8>, _layout: Layout) {
            self.dealloc_count.set(self.dealloc_count.get() + 1);
        }
    }

    struct DropTrack<'a> {
        val: usize,
        drops: &'a AtomicUsize,
    }

    impl Drop for DropTrack<'_> {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn push_pop_grow_and_drop() {
        let alloc = BumpAlloc::new(usize::MAX);
        let drops = AtomicUsize::new(0);
        {
            let mut v = Vec::new_in(&alloc);
            assert!(v.is_empty());
            assert_eq!(v.capacity(), 0);
            assert_eq!(alloc.alloc_count.get(), 0);

            for i in 0..20 {
                v.push(DropTrack { val: i, drops: &drops });
            }
            assert_eq!(v.len(), 20);
            assert!(v.capacity() >= 20);
            assert_eq!(v.pop().unwrap().val, 19);
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        }
        assert_eq!(drops.load(Ordering::Relaxed), 20);
        assert_eq!(alloc.alloc_count.get(), alloc.dealloc_count.get());
    }

    #[test]
    fn insert_remove_swap_remove_retain_dedup() {
        let alloc = BumpAlloc::new(usize::MAX);
        let mut v = Vec::new_in(&alloc);
        for x in [1, 2, 2, 3, 4, 4, 4, 5] {
            v.push(x);
        }
        v.dedup();
        assert_eq!(v.as_slice(), &[1, 2, 3, 4, 5]);

        v.insert(2, 99);
        assert_eq!(v.as_slice(), &[1, 2, 99, 3, 4, 5]);

        assert_eq!(v.remove(2), 99);
        assert_eq!(v.as_slice(), &[1, 2, 3, 4, 5]);

        assert_eq!(v.swap_remove(1), 2);
        assert_eq!(v.as_slice(), &[1, 5, 3, 4]);

        v.retain(|&x| x % 2 == 1);
        assert_eq!(v.as_slice(), &[1, 5, 3]);
    }

    #[test]
    fn drain_and_into_iter_and_zst() {
        let alloc = BumpAlloc::new(usize::MAX);
        let drops = AtomicUsize::new(0);
        {
            let mut v = Vec::new_in(&alloc);
            for i in 0..6 {
                v.push(DropTrack { val: i, drops: &drops });
            }
            {
                let mut d = v.drain(1..4);
                assert_eq!(d.next().unwrap().val, 1);
                assert_eq!(d.next_back().unwrap().val, 3);
                // 2 is dropped when `d` drops
            }
            assert_eq!(drops.load(Ordering::Relaxed), 3);
            assert_eq!(v.len(), 3);
            assert_eq!(v[0].val, 0);
            assert_eq!(v[1].val, 4);
            assert_eq!(v[2].val, 5);

            let mut it = v.into_iter();
            assert_eq!(it.next().unwrap().val, 0);
            // 4 and 5 dropped when `it` drops
        }
        assert_eq!(drops.load(Ordering::Relaxed), 6);
        assert_eq!(alloc.alloc_count.get(), alloc.dealloc_count.get());

        // ZSTs should never allocate
        let zst_alloc = BumpAlloc::new(0);
        let mut zv = Vec::<(), &BumpAlloc>::new_in(&zst_alloc);
        assert_eq!(zv.capacity(), usize::MAX);
        for _ in 0..100 {
            zv.push(());
        }
        assert_eq!(zv.len(), 100);
        assert_eq!(zst_alloc.alloc_count.get(), 0);
        assert_eq!(zv.into_iter().count(), 100);
    }

    #[test]
    fn try_reserve_and_try_push_oom() {
        let alloc = BumpAlloc::new(1);
        let mut v = Vec::new_in(&alloc);
        v.push(10);
        v.push(20);
        let cap = v.capacity();
        while v.len() < cap {
            assert!(v.push_within_capacity(1).is_ok());
        }
        assert_eq!(v.push_within_capacity(99), Err(99));
        assert_eq!(v.try_push(77), Err(77));
        assert_eq!(v.len(), cap);
    }

    #[test]
    fn pop_if() {
        let mut v = Vec::new_in(*ALLOCATOR);
        v.push(10);
        v.push(20);
        v.push(30);
        let cap = v.capacity();
        while v.len() < cap {
            assert!(v.push_within_capacity(1).is_ok());
        }
        assert_eq!(v.pop_if(|v| *v == 20), Some(20));
        assert!(v.len() == 2);
    }
}
