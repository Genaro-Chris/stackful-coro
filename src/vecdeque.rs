#![allow(unexpected_cfgs)]

use core::{
    alloc::{Allocator, Layout},
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    iter::FusedIterator,
    marker::PhantomData,
    mem::{ManuallyDrop, align_of, size_of},
    ops::{Bound, Index, IndexMut, RangeBounds},
    ptr::{self, NonNull},
    slice,
};

#[cfg(feature = "std")]
extern crate std;

/// Default allocator used by [`VecDeque`] when no custom allocator type is specified.
///
/// Uses `std::alloc::Global` when the `std` feature is enabled, and falls back
/// to [`crate::allocator::HeapAllocator`] in `no_std` mode.
#[cfg(feature = "std")]
pub type DefaultAllocator = std::alloc::Global;

/// Default allocator used by [`VecDeque`] when no custom allocator type is specified.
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

/// Error returned by fallible reservation methods such as [`VecDeque::try_reserve`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TryReserveError {
    /// Requested capacity exceeds `isize::MAX` bytes or overflows `usize`.
    CapacityOverflow,
    /// Underlying allocator failed to satisfy the layout request.
    AllocError { layout: Layout },
}

/// A double-ended queue implemented with a growable power-of-two ring buffer,
/// parameterized over an [`Allocator`] that falls back to
/// [`crate::allocator::HeapAllocator`] in `no_std` mode.
pub struct VecDeque<T, A: Allocator = DefaultAllocator> {
    ptr: NonNull<T>,
    cap: usize,
    head: usize,
    len: usize,
    alloc: A,
}

unsafe impl<T: Send, A: Allocator + Send> Send for VecDeque<T, A> {}
unsafe impl<T: Sync, A: Allocator + Sync> Sync for VecDeque<T, A> {}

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
        2
    }
}

#[cold]
#[inline(never)]
fn capacity_overflow() -> ! {
    panic!("VecDeque capacity overflow")
}

#[cold]
#[inline(never)]
fn alloc_failed(layout: Layout) -> ! {
    panic!(
        "VecDeque memory allocation of {} bytes (align {}) failed",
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

#[inline(always)]
unsafe fn shift_left_by_one<T>(base: *mut T, cap: usize, src: usize, count: usize) {
    if count == 0 {
        return;
    }
    unsafe {
        if src == 0 {
            ptr::copy_nonoverlapping(base, base.add(cap - 1), 1);
            if count > 1 {
                ptr::copy(base.add(1), base, count - 1);
            }
        } else if src + count <= cap {
            ptr::copy(base.add(src), base.add(src - 1), count);
        } else {
            let first = cap - src;
            let second = count - first;
            ptr::copy(base.add(src), base.add(src - 1), first);
            ptr::copy_nonoverlapping(base, base.add(cap - 1), 1);
            if second > 1 {
                ptr::copy(base.add(1), base, second - 1);
            }
        }
    }
}

#[inline(always)]
unsafe fn shift_right_by_one<T>(base: *mut T, cap: usize, src: usize, count: usize) {
    if count == 0 {
        return;
    }
    unsafe {
        if src + count < cap {
            ptr::copy(base.add(src), base.add(src + 1), count);
        } else {
            let first = cap - src;
            let second = count - first;
            if second > 0 {
                ptr::copy(base, base.add(1), second);
            }
            ptr::copy_nonoverlapping(base.add(cap - 1), base, 1);
            if first > 1 {
                ptr::copy(base.add(src), base.add(src + 1), first - 1);
            }
        }
    }
}

impl<T> VecDeque<T, DefaultAllocator> {
    /// Creates an empty `VecDeque<T>` without allocating.
    #[inline]
    pub const fn new() -> Self {
        Self::new_in(default_allocator())
    }

    /// Creates an empty `VecDeque<T>` with space for at least `capacity` elements.
    #[inline]
    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_capacity_in(capacity, default_allocator())
    }

    /// Creates a `VecDeque<T>` containing `n` clones of `elem`.
    pub fn from_elem(elem: T, n: usize) -> Self
    where
        T: Clone,
    {
        Self::from_elem_in(elem, n, default_allocator())
    }

    /// Creates a `VecDeque<T>` from a fixed-size array with a single allocation and copy.
    pub fn from_array<const N: usize>(arr: [T; N]) -> Self {
        Self::from_array_in(arr, default_allocator())
    }
}

impl<T, A: Allocator> VecDeque<T, A> {
    /// Creates an empty `VecDeque<T, A>` in the given allocator without allocating.
    #[inline]
    pub const fn new_in(alloc: A) -> Self {
        Self {
            ptr: NonNull::dangling(),
            cap: const { if is_zst::<T>() { usize::MAX } else { 0 } },
            head: 0,
            len: 0,
            alloc,
        }
    }

    /// Creates an empty `VecDeque<T, A>` with space for at least `capacity` elements.
    #[inline]
    pub fn with_capacity_in(capacity: usize, alloc: A) -> Self {
        match Self::try_with_capacity_in(capacity, alloc) {
            Ok(deq) => deq,
            Err(err) => handle_reserve_error(err),
        }
    }

    /// Attempts to create an empty `VecDeque<T, A>` with space for at least `capacity` elements.
    pub fn try_with_capacity_in(capacity: usize, alloc: A) -> Result<Self, TryReserveError> {
        if is_zst::<T>() || capacity == 0 {
            return Ok(Self::new_in(alloc));
        }

        let alloc_cap = capacity
            .checked_next_power_of_two()
            .ok_or(TryReserveError::CapacityOverflow)?;
        let layout = Layout::array::<T>(alloc_cap).map_err(|_| TryReserveError::CapacityOverflow)?;
        let ptr = alloc
            .allocate(layout)
            .map_err(|_| TryReserveError::AllocError { layout })?;

        Ok(Self {
            ptr: ptr.cast(),
            cap: alloc_cap,
            head: 0,
            len: 0,
            alloc,
        })
    }

    /// Creates a `VecDeque<T, A>` containing `n` clones of `elem` in `alloc`.
    pub fn from_elem_in(elem: T, n: usize, alloc: A) -> Self
    where
        T: Clone,
    {
        let mut deq = Self::with_capacity_in(n, alloc);
        if n > 0 {
            for _ in 0..n - 1 {
                deq.push_back(elem.clone());
            }
            deq.push_back(elem);
        }
        deq
    }

    /// Creates a `VecDeque<T, A>` from a fixed-size array in `alloc` with a single allocation and copy.
    pub fn from_array_in<const N: usize>(arr: [T; N], alloc: A) -> Self {
        let mut deq = Self::with_capacity_in(N, alloc);
        if N > 0 {
            let arr = ManuallyDrop::new(arr);
            unsafe {
                ptr::copy_nonoverlapping(arr.as_ptr(), deq.ptr.as_ptr(), N);
            }
            deq.len = N;
        }
        deq
    }

    /// Returns the number of elements the deque can hold without reallocating.
    #[inline(always)]
    pub const fn capacity(&self) -> usize {
        self.cap
    }

    /// Returns the number of elements in the deque.
    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the deque contains no elements.
    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns a reference to the underlying allocator.
    #[inline(always)]
    pub const fn allocator(&self) -> &A {
        &self.alloc
    }

    /// Maps a logical index `idx` to a physical buffer index.
    #[inline(always)]
    const fn to_physical_idx(&self, idx: usize) -> usize {
        if is_zst::<T>() {
            0
        } else {
            self.head.wrapping_add(idx) & (self.cap - 1)
        }
    }

    /// Returns `true` if the underlying ring buffer wraps around the end of the allocation.
    #[inline(always)]
    const fn is_wrapped(&self) -> bool {
        !is_zst::<T>() && self.cap != 0 && self.head + self.len > self.cap
    }

    /// Returns a pair of slices which contain, in order, the contents of the `VecDeque`.
    #[inline]
    pub fn as_slices(&self) -> (&[T], &[T]) {
        if is_zst::<T>() || self.len == 0 {
            return (unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) }, &[]);
        }
        let head = self.head;
        let first_len = (self.cap - head).min(self.len);
        let second_len = self.len - first_len;
        unsafe {
            let base = self.ptr.as_ptr();
            let first = slice::from_raw_parts(base.add(head), first_len);
            let second = if second_len > 0 {
                slice::from_raw_parts(base, second_len)
            } else {
                &[]
            };
            (first, second)
        }
    }

    /// Returns a pair of mutable slices which contain, in order, the contents of the `VecDeque`.
    #[inline]
    pub fn as_mut_slices(&mut self) -> (&mut [T], &mut [T]) {
        if is_zst::<T>() || self.len == 0 {
            return (unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }, &mut []);
        }
        let head = self.head;
        let first_len = (self.cap - head).min(self.len);
        let second_len = self.len - first_len;
        unsafe {
            let base = self.ptr.as_ptr();
            let first = slice::from_raw_parts_mut(base.add(head), first_len);
            let second = if second_len > 0 {
                slice::from_raw_parts_mut(base, second_len)
            } else {
                &mut []
            };
            (first, second)
        }
    }

    /// Rearranges the internal storage of this `VecDeque` so it is one contiguous
    /// slice, which is then returned.
    pub fn make_contiguous(&mut self) -> &mut [T] {
        if is_zst::<T>() || self.len == 0 {
            return unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) };
        }

        let head = self.head;
        let len = self.len;
        let cap = self.cap;

        if head + len <= cap {
            return unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr().add(head), len) };
        }

        let base = self.ptr.as_ptr();
        let head_len = cap - head;
        let tail_len = len - head_len;

        unsafe {
            if len <= head {
                // Enough free space before `head`: move `B` (`[0..tail_len]`) to `[head_len..len]`
                // and `A` (`[head..cap]`) to `[0..head_len]`.
                ptr::copy(base, base.add(head_len), tail_len);
                ptr::copy_nonoverlapping(base.add(head), base, head_len);
            } else {
                // Pack `B` and `A` contiguously at `[0..len]` and rotate into `A ++ B`.
                ptr::copy(base.add(head), base.add(tail_len), head_len);
                slice::from_raw_parts_mut(base, len).rotate_left(tail_len);
            }
        }
        self.head = 0;
        unsafe { slice::from_raw_parts_mut(base, len) }
    }

    /// Provides a reference to the element at the given index, or `None` if out of bounds.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len {
            return None;
        }
        let phys = self.to_physical_idx(index);
        Some(unsafe { &*self.ptr.as_ptr().add(phys) })
    }

    /// Provides a mutable reference to the element at the given index, or `None` if out of bounds.
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.len {
            return None;
        }
        let phys = self.to_physical_idx(index);
        Some(unsafe { &mut *self.ptr.as_ptr().add(phys) })
    }

    /// Swaps elements at indices `i` and `j`.
    #[inline]
    pub fn swap(&mut self, i: usize, j: usize) {
        if i >= self.len {
            index_out_of_bounds(i, self.len);
        }
        if j >= self.len {
            index_out_of_bounds(j, self.len);
        }
        if i == j {
            return;
        }
        let pi = self.to_physical_idx(i);
        let pj = self.to_physical_idx(j);
        unsafe {
            let base = self.ptr.as_ptr();
            ptr::swap(base.add(pi), base.add(pj));
        }
    }

    /// Provides a reference to the front element, or `None` if empty.
    #[inline]
    pub fn front(&self) -> Option<&T> {
        self.get(0)
    }

    /// Provides a mutable reference to the front element, or `None` if empty.
    #[inline]
    pub fn front_mut(&mut self) -> Option<&mut T> {
        self.get_mut(0)
    }

    /// Provides a reference to the back element, or `None` if empty.
    #[inline]
    pub fn back(&self) -> Option<&T> {
        if self.len == 0 {
            None
        } else {
            self.get(self.len - 1)
        }
    }

    /// Provides a mutable reference to the back element, or `None` if empty.
    #[inline]
    pub fn back_mut(&mut self) -> Option<&mut T> {
        if self.len == 0 {
            None
        } else {
            self.get_mut(self.len - 1)
        }
    }

    /// Returns a front-to-back iterator.
    #[inline]
    pub fn iter(&self) -> Iter<'_, T> {
        let (a, b) = self.as_slices();
        Iter {
            i1: a.iter(),
            i2: b.iter(),
        }
    }

    /// Returns a front-to-back mutable iterator.
    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        let (a, b) = self.as_mut_slices();
        IterMut {
            i1: a.iter_mut(),
            i2: b.iter_mut(),
        }
    }

    /// Returns `true` if the `VecDeque` contains an element equal to the given value.
    #[inline]
    pub fn contains(&self, x: &T) -> bool
    where
        T: PartialEq,
    {
        let (a, b) = self.as_slices();
        a.contains(x) || b.contains(x)
    }

    /// Reserves capacity for at least `additional` more elements.
    #[inline]
    pub fn reserve(&mut self, additional: usize) {
        if additional > self.cap - self.len
            && let Err(err) = self.try_reserve_impl(additional)
        {
            handle_reserve_error(err);
        }
    }

    /// Reserves capacity for at least `additional` more elements.
    #[inline]
    pub fn reserve_exact(&mut self, additional: usize) {
        self.reserve(additional);
    }

    /// Tries to reserve capacity for at least `additional` more elements.
    #[inline]
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), TryReserveError> {
        if additional <= self.cap - self.len {
            return Ok(());
        }
        self.try_reserve_impl(additional)
    }

    /// Tries to reserve capacity for at least `additional` more elements.
    #[inline]
    pub fn try_reserve_exact(&mut self, additional: usize) -> Result<(), TryReserveError> {
        self.try_reserve(additional)
    }

    #[cold]
    #[inline(never)]
    fn grow_one(&mut self) {
        if let Err(err) = self.try_reserve_impl(1) {
            handle_reserve_error(err);
        }
    }

    #[cold]
    #[inline(never)]
    fn try_reserve_impl(&mut self, additional: usize) -> Result<(), TryReserveError> {
        if is_zst::<T>() {
            return Err(TryReserveError::CapacityOverflow);
        }

        let required_cap = self
            .len
            .checked_add(additional)
            .ok_or(TryReserveError::CapacityOverflow)?;

        let req_pow2 = required_cap
            .checked_next_power_of_two()
            .ok_or(TryReserveError::CapacityOverflow)?;
        let new_cap = req_pow2
            .max(self.cap.saturating_mul(2))
            .max(initial_non_zst_cap::<T>());

        let new_layout =
            Layout::array::<T>(new_cap).map_err(|_| TryReserveError::CapacityOverflow)?;

        if self.cap == 0 {
            let new_ptr = self
                .alloc
                .allocate(new_layout)
                .map_err(|_| TryReserveError::AllocError { layout: new_layout })?;
            self.ptr = new_ptr.cast();
            self.cap = new_cap;
            self.head = 0;
            return Ok(());
        }

        let old_cap = self.cap;
        let old_layout = unsafe {
            Layout::from_size_align_unchecked(old_cap * size_of::<T>(), align_of::<T>())
        };
        let new_ptr = unsafe { self.alloc.grow(self.ptr.cast(), old_layout, new_layout) }
            .map_err(|_| TryReserveError::AllocError { layout: new_layout })?;

        let base: *mut T = new_ptr.cast::<T>().as_ptr();
        self.ptr = new_ptr.cast();
        self.cap = new_cap;

        // Unwrap ring buffer if the existing elements crossed `old_cap`.
        if self.head + self.len > old_cap {
            let head_len = old_cap - self.head;
            let tail_len = self.len - head_len;
            unsafe {
                if tail_len <= head_len {
                    ptr::copy_nonoverlapping(base, base.add(old_cap), tail_len);
                } else {
                    let new_head = new_cap - head_len;
                    ptr::copy_nonoverlapping(base.add(self.head), base.add(new_head), head_len);
                    self.head = new_head;
                }
            }
        }

        Ok(())
    }

    /// Shrinks the capacity of the deque as much as possible.
    #[inline]
    pub fn shrink_to_fit(&mut self) {
        self.shrink_to(0);
    }

    /// Shrinks the capacity of the deque with a lower bound.
    pub fn shrink_to(&mut self, min_capacity: usize) {
        if is_zst::<T>() || self.cap == 0 {
            return;
        }
        let min_req = min_capacity.max(self.len);
        if min_req == 0 {
            let old_layout = unsafe {
                Layout::from_size_align_unchecked(self.cap * size_of::<T>(), align_of::<T>())
            };
            unsafe {
                self.alloc.deallocate(self.ptr.cast(), old_layout);
            }
            self.ptr = NonNull::dangling();
            self.cap = 0;
            self.head = 0;
            return;
        }

        let Some(target_cap) = min_req.checked_next_power_of_two() else {
            return;
        };
        if target_cap >= self.cap {
            return;
        }

        // Move elements into `[0..self.len]` so they fit inside `[0..target_cap]`.
        if self.is_wrapped() || self.head + self.len > target_cap {
            self.make_contiguous();
            if self.head != 0 && self.head + self.len > target_cap {
                unsafe {
                    let base = self.ptr.as_ptr();
                    ptr::copy(base.add(self.head), base, self.len);
                }
                self.head = 0;
            }
        }

        let old_layout = unsafe {
            Layout::from_size_align_unchecked(self.cap * size_of::<T>(), align_of::<T>())
        };
        let new_layout = unsafe {
            Layout::from_size_align_unchecked(target_cap * size_of::<T>(), align_of::<T>())
        };
        if let Ok(new_ptr) = unsafe { self.alloc.shrink(self.ptr.cast(), old_layout, new_layout) }
        {
            self.ptr = new_ptr.cast();
            self.cap = target_cap;
        }
    }

    /// Prepends an element to the deque.
    #[inline]
    pub fn push_front(&mut self, value: T) {
        if self.len == self.cap {
            self.grow_one();
        }
        if !is_zst::<T>() {
            self.head = self.head.wrapping_sub(1) & (self.cap - 1);
            unsafe {
                ptr::write(self.ptr.as_ptr().add(self.head), value);
            }
        } else {
            let _ = value;
        }
        self.len += 1;
    }

    /// Appends an element to the back of the deque.
    #[inline]
    pub fn push_back(&mut self, value: T) {
        if self.len == self.cap {
            self.grow_one();
        }
        let phys = self.to_physical_idx(self.len);
        unsafe {
            ptr::write(self.ptr.as_ptr().add(phys), value);
        }
        self.len += 1;
    }

    /// Prepends an element if there is spare capacity, returning `Err(value)` otherwise.
    #[inline]
    pub fn push_front_within_capacity(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap {
            return Err(value);
        }
        if !is_zst::<T>() {
            self.head = self.head.wrapping_sub(1) & (self.cap - 1);
            unsafe {
                ptr::write(self.ptr.as_ptr().add(self.head), value);
            }
        } else {
            let _ = value;
        }
        self.len += 1;
        Ok(())
    }

    /// Appends an element if there is spare capacity, returning `Err(value)` otherwise.
    #[inline]
    pub fn push_back_within_capacity(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap {
            return Err(value);
        }
        let phys = self.to_physical_idx(self.len);
        unsafe {
            ptr::write(self.ptr.as_ptr().add(phys), value);
        }
        self.len += 1;
        Ok(())
    }

    /// Attempts to prepend an element, growing if necessary and returning `Err(value)` on OOM.
    #[inline]
    pub fn try_push_front(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap && self.try_reserve_impl(1).is_err() {
            return Err(value);
        }
        if !is_zst::<T>() {
            self.head = self.head.wrapping_sub(1) & (self.cap - 1);
            unsafe {
                ptr::write(self.ptr.as_ptr().add(self.head), value);
            }
        } else {
            let _ = value;
        }
        self.len += 1;
        Ok(())
    }

    /// Attempts to append an element, growing if necessary and returning `Err(value)` on OOM.
    #[inline]
    pub fn try_push_back(&mut self, value: T) -> Result<(), T> {
        if self.len == self.cap && self.try_reserve_impl(1).is_err() {
            return Err(value);
        }
        let phys = self.to_physical_idx(self.len);
        unsafe {
            ptr::write(self.ptr.as_ptr().add(phys), value);
        }
        self.len += 1;
        Ok(())
    }

    /// Removes the first element and returns it, or `None` if the `VecDeque` is empty.
    #[inline]
    pub fn pop_front(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let val = unsafe { ptr::read(self.ptr.as_ptr().add(self.head)) };
        if !is_zst::<T>() {
            self.head = self.head.wrapping_add(1) & (self.cap - 1);
        }
        self.len -= 1;
        Some(val)
    }

    /// Removes the last element and returns it, or `None` if the `VecDeque` is empty.
    #[inline]
    pub fn pop_back(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        let phys = self.to_physical_idx(self.len);
        Some(unsafe { ptr::read(self.ptr.as_ptr().add(phys)) })
    }

    /// Removes and returns the first element if `predicate` returns `true`.
    #[inline]
    pub fn pop_front_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        let first = self.front_mut()?;
        if predicate(first) {
            self.pop_front()
        } else {
            None
        }
    }

    /// Removes and returns the last element if `predicate` returns `true`.
    #[inline]
    pub fn pop_back_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        let last = self.back_mut()?;
        if predicate(last) {
            self.pop_back()
        } else {
            None
        }
    }

    /// Inserts an element at `index`, shifting whichever end is closer.
    pub fn insert(&mut self, index: usize, value: T) {
        if index > self.len {
            index_out_of_bounds(index, self.len);
        }
        if index == 0 {
            self.push_front(value);
            return;
        }
        if index == self.len {
            self.push_back(value);
            return;
        }
        if self.len == self.cap {
            self.grow_one();
        }

        if is_zst::<T>() {
            self.len += 1;
            let _ = value;
            return;
        }

        let base = self.ptr.as_ptr();
        let cap = self.cap;
        unsafe {
            if index <= self.len / 2 {
                shift_left_by_one(base, cap, self.head, index);
                self.head = self.head.wrapping_sub(1) & (cap - 1);
                let dst = self.to_physical_idx(index);
                ptr::write(base.add(dst), value);
            } else {
                let src = self.to_physical_idx(index);
                shift_right_by_one(base, cap, src, self.len - index);
                ptr::write(base.add(src), value);
            }
        }
        self.len += 1;
    }

    /// Removes and returns the element at `index`, or `None` if `index` is out of bounds.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if index >= self.len {
            return None;
        }
        if index == 0 {
            return self.pop_front();
        }
        if index == self.len - 1 {
            return self.pop_back();
        }

        let phys = self.to_physical_idx(index);
        let base = self.ptr.as_ptr();
        let val = unsafe { ptr::read(base.add(phys)) };

        if !is_zst::<T>() {
            let cap = self.cap;
            unsafe {
                if index < self.len / 2 {
                    shift_right_by_one(base, cap, self.head, index);
                    self.head = self.head.wrapping_add(1) & (cap - 1);
                } else {
                    let next = self.to_physical_idx(index + 1);
                    shift_left_by_one(base, cap, next, self.len - index - 1);
                }
            }
        }
        self.len -= 1;
        Some(val)
    }

    /// Removes an element from anywhere in the deque and returns it, replacing it
    /// with the first element in `O(1)` time.
    #[inline]
    pub fn swap_remove_front(&mut self, index: usize) -> Option<T> {
        let len = self.len;
        if index >= len {
            return None;
        }
        if index == 0 {
            return self.pop_front();
        }
        let phys = self.to_physical_idx(index);
        let head = self.head;
        unsafe {
            let base = self.ptr.as_ptr();
            let val = ptr::read(base.add(phys));
            ptr::copy_nonoverlapping(base.add(head), base.add(phys), 1);
            if !is_zst::<T>() {
                self.head = head.wrapping_add(1) & (self.cap - 1);
            }
            self.len = len - 1;
            Some(val)
        }
    }

    /// Removes an element from anywhere in the deque and returns it, replacing it
    /// with the last element in `O(1)` time.
    #[inline]
    pub fn swap_remove_back(&mut self, index: usize) -> Option<T> {
        let len = self.len;
        if index >= len {
            return None;
        }
        if index == len - 1 {
            return self.pop_back();
        }
        let phys = self.to_physical_idx(index);
        let last = self.to_physical_idx(len - 1);
        unsafe {
            let base = self.ptr.as_ptr();
            let val = ptr::read(base.add(phys));
            ptr::copy_nonoverlapping(base.add(last), base.add(phys), 1);
            self.len = len - 1;
            Some(val)
        }
    }

    /// Shortens the deque, keeping the first `len` elements and dropping the rest.
    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        let drop_cnt = self.len - len;
        let old_len = self.len;
        self.len = len;

        if is_zst::<T>() {
            let base = self.ptr.as_ptr();
            unsafe {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base, drop_cnt));
            }
            return;
        }

        let start = (self.head.wrapping_add(len)) & (self.cap - 1);
        let base = self.ptr.as_ptr();
        let first_len = (self.cap - start).min(drop_cnt);
        let second_len = drop_cnt - first_len;
        let _ = old_len;

        unsafe {
            struct DropTailOnPanic<T>(*mut T, usize);
            impl<T> Drop for DropTailOnPanic<T> {
                fn drop(&mut self) {
                    if self.1 > 0 {
                        unsafe {
                            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.0, self.1));
                        }
                    }
                }
            }

            let _second_guard = DropTailOnPanic(base, second_len);
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base.add(start), first_len));
        }
    }

    /// Clears the deque, removing all values without freeing capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.truncate(0);
        self.head = 0;
    }

    /// Rotates the deque `n` places to the left in-place.
    pub fn rotate_left(&mut self, n: usize) {
        if self.len <= 1 {
            return;
        }
        let n = n % self.len;
        if n == 0 {
            return;
        }
        if !is_zst::<T>() && self.len == self.cap {
            self.head = self.head.wrapping_add(n) & (self.cap - 1);
            return;
        }
        if n <= self.len / 2 {
            for _ in 0..n {
                if let Some(v) = self.pop_front() {
                    self.push_back(v);
                }
            }
        } else {
            for _ in 0..(self.len - n) {
                if let Some(v) = self.pop_back() {
                    self.push_front(v);
                }
            }
        }
    }

    /// Rotates the deque `n` places to the right in-place.
    pub fn rotate_right(&mut self, n: usize) {
        if self.len <= 1 {
            return;
        }
        let n = n % self.len;
        if n == 0 {
            return;
        }
        self.rotate_left(self.len - n);
    }

    /// Moves all elements of `other` into `self`, leaving `other` empty.
    pub fn append<A2: Allocator>(&mut self, other: &mut VecDeque<T, A2>) {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len);
        if is_zst::<T>() {
            self.len += other.len;
            other.len = 0;
            return;
        }

        let (a, b) = other.as_slices();
        let a_len = a.len();
        let b_len = b.len();
        let a_ptr = a.as_ptr();
        let b_ptr = b.as_ptr();
        other.len = 0;
        other.head = 0;

        unsafe {
            self.copy_slice_to_back(a_ptr, a_len);
            if b_len > 0 {
                self.copy_slice_to_back(b_ptr, b_len);
            }
        }
    }

    /// Clones and appends all elements in `other` to the back of `self`.
    pub fn extend_from_slice(&mut self, other: &[T])
    where
        T: Clone,
    {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len());
        for item in other {
            self.push_back(item.clone());
        }
    }

    /// Copies all `Copy` elements from `other` into the back of `self`.
    #[inline]
    pub fn push_slice(&mut self, other: &[T])
    where
        T: Copy,
    {
        if other.is_empty() {
            return;
        }
        self.reserve(other.len());
        if is_zst::<T>() {
            self.len += other.len();
            return;
        }
        unsafe {
            self.copy_slice_to_back(other.as_ptr(), other.len());
        }
    }

    /// # Safety
    /// `self.cap - self.len >= count`, `!is_zst::<T>()`, `src` valid for `count` reads and non-overlapping.
    #[inline]
    unsafe fn copy_slice_to_back(&mut self, src: *const T, count: usize) {
        if count == 0 {
            return;
        }
        let start = self.to_physical_idx(self.len);
        let first_len = (self.cap - start).min(count);
        let second_len = count - first_len;
        let base = self.ptr.as_ptr();
        unsafe {
            ptr::copy_nonoverlapping(src, base.add(start), first_len);
            if second_len > 0 {
                ptr::copy_nonoverlapping(src.add(first_len), base, second_len);
            }
        }
        self.len += count;
    }

    /// Resizes the `VecDeque` in-place so that `len` is equal to `new_len`.
    pub fn resize(&mut self, new_len: usize, value: T)
    where
        T: Clone,
    {
        if new_len <= self.len {
            self.truncate(new_len);
            return;
        }
        let add = new_len - self.len;
        self.reserve(add);
        for _ in 0..add - 1 {
            self.push_back(value.clone());
        }
        self.push_back(value);
    }

    /// Resizes the `VecDeque` in-place so that `len` is equal to `new_len`,
    /// generating new elements with `generator`.
    pub fn resize_with<F>(&mut self, new_len: usize, mut generator: F)
    where
        F: FnMut() -> T,
    {
        if new_len <= self.len {
            self.truncate(new_len);
            return;
        }
        let add = new_len - self.len;
        self.reserve(add);
        for _ in 0..add {
            self.push_back(generator());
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
        struct ShiftOnDrop<'a, T, A: Allocator> {
            deq: &'a mut VecDeque<T, A>,
            read: usize,
            write: usize,
            original_len: usize,
        }

        impl<T, A: Allocator> Drop for ShiftOnDrop<'_, T, A> {
            fn drop(&mut self) {
                if self.read != self.write && self.read < self.original_len {
                    let rem = self.original_len - self.read;
                    if !is_zst::<T>() {
                        let base = self.deq.ptr.as_ptr();
                        for i in 0..rem {
                            let src = self.deq.to_physical_idx(self.read + i);
                            let dst = self.deq.to_physical_idx(self.write + i);
                            unsafe {
                                ptr::copy_nonoverlapping(base.add(src), base.add(dst), 1);
                            }
                        }
                    }
                }
                self.deq.len = self.write + (self.original_len - self.read);
            }
        }

        let original_len = self.len;
        let mut g = ShiftOnDrop {
            deq: self,
            read: 0,
            write: 0,
            original_len,
        };

        while g.read < original_len {
            let phys_r = g.deq.to_physical_idx(g.read);
            let cur = unsafe { &mut *g.deq.ptr.as_ptr().add(phys_r) };
            if f(cur) {
                if g.read != g.write && !is_zst::<T>() {
                    let phys_w = g.deq.to_physical_idx(g.write);
                    unsafe {
                        let base = g.deq.ptr.as_ptr();
                        ptr::copy_nonoverlapping(base.add(phys_r), base.add(phys_w), 1);
                    }
                }
                g.write += 1;
                g.read += 1;
            } else {
                g.read += 1;
                unsafe {
                    ptr::drop_in_place(cur);
                }
            }
        }
    }

    /// Splits the deque into two at `at`, returning a newly allocated `VecDeque`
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
        if other_len == 0 {
            return other;
        }
        if is_zst::<T>() {
            other.len = other_len;
            self.len = at;
            return other;
        }

        let start = self.to_physical_idx(at);
        let first_len = (self.cap - start).min(other_len);
        let second_len = other_len - first_len;
        let src_base = self.ptr.as_ptr();
        unsafe {
            other.copy_slice_to_back(src_base.add(start), first_len);
            if second_len > 0 {
                other.copy_slice_to_back(src_base, second_len);
            }
        }
        self.len = at;
        other
    }

    /// Removes the specified range from the deque in bulk, returning all removed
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

        // Leak-safe: if `Drain` is leaked via `mem::forget`, only `0..start` stays live.
        self.len = start;

        Drain {
            deq: NonNull::from(self),
            start,
            idx: start,
            end,
            tail_start: end,
            tail_len: len - end,
            _marker: PhantomData,
        }
    }
}

impl<T, A: Allocator> Drop for VecDeque<T, A> {
    fn drop(&mut self) {
        struct DeallocGuard<'a, T, A: Allocator>(&'a mut VecDeque<T, A>);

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
        if len == 0 {
            let _guard = DeallocGuard(self);
            return;
        }

        if is_zst::<T>() {
            self.len = 0;
            let ptr = self.ptr;
            let _guard = DeallocGuard(self);
            unsafe {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(ptr.as_ptr(), len));
            }
            return;
        }

        let head = self.head;
        let first_len = (self.cap - head).min(len);
        let second_len = len - first_len;
        self.len = 0;
        let guard = DeallocGuard(self);
        let base = guard.0.ptr.as_ptr();

        struct DropSecondOnPanic<T>(*mut T, usize);
        impl<T> Drop for DropSecondOnPanic<T> {
            fn drop(&mut self) {
                if self.1 > 0 {
                    unsafe {
                        ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.0, self.1));
                    }
                }
            }
        }

        unsafe {
            let _second_guard = DropSecondOnPanic(base, second_len);
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base.add(head), first_len));
        }
    }
}

impl<T, A: Allocator + Default> Default for VecDeque<T, A> {
    #[inline]
    fn default() -> Self {
        Self::new_in(A::default())
    }
}

impl<T: Clone, A: Allocator + Clone> Clone for VecDeque<T, A> {
    fn clone(&self) -> Self {
        let mut new_deq = Self::with_capacity_in(self.len, self.alloc.clone());
        let (a, b) = self.as_slices();
        for item in a {
            new_deq.push_back(item.clone());
        }
        for item in b {
            new_deq.push_back(item.clone());
        }
        new_deq
    }
}

impl<T, A: Allocator> Index<usize> for VecDeque<T, A> {
    type Output = T;

    #[inline(always)]
    fn index(&self, index: usize) -> &Self::Output {
        match self.get(index) {
            Some(v) => v,
            None => index_out_of_bounds(index, self.len),
        }
    }
}

impl<T, A: Allocator> IndexMut<usize> for VecDeque<T, A> {
    #[inline(always)]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        let len = self.len;
        match self.get_mut(index) {
            Some(v) => v,
            None => index_out_of_bounds(index, len),
        }
    }
}

impl<T: PartialEq, U: PartialEq, A1: Allocator, A2: Allocator> PartialEq<VecDeque<U, A2>>
    for VecDeque<T, A1>
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U, A2>) -> bool {
        if self.len != other.len {
            return false;
        }
        let (sa1, sa2) = self.as_slices();
        let (sb1, sb2) = other.as_slices();
        if sa1.len() == sb1.len() {
            sa1 == sb1 && sa2 == sb2
        } else if sa1.len() < sb1.len() {
            let mid = sa1.len();
            sa1 == &sb1[..mid] && &sa2[..sb1.len() - mid] == &sb1[mid..] && &sa2[sb1.len() - mid..] == sb2
        } else {
            let mid = sb1.len();
            &sa1[..mid] == sb1 && &sa1[mid..] == &sb2[..sa1.len() - mid] && sa2 == &sb2[sa1.len() - mid..]
        }
    }
}

impl<T: Eq, A: Allocator> Eq for VecDeque<T, A> {}

impl<T: PartialOrd, A1: Allocator, A2: Allocator> PartialOrd<VecDeque<T, A2>> for VecDeque<T, A1> {
    fn partial_cmp(&self, other: &VecDeque<T, A2>) -> Option<Ordering> {
        self.iter().partial_cmp(other.iter())
    }
}

impl<T: Ord, A: Allocator> Ord for VecDeque<T, A> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.iter().cmp(other.iter())
    }
}

impl<T: Hash, A: Allocator> Hash for VecDeque<T, A> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.len);
        let (a, b) = self.as_slices();
        for item in a {
            item.hash(state);
        }
        for item in b {
            item.hash(state);
        }
    }
}

impl<T: fmt::Debug, A: Allocator> fmt::Debug for VecDeque<T, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T, A: Allocator> Extend<T> for VecDeque<T, A> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        if lower > 0 {
            self.reserve(lower);
        }
        for item in iter {
            self.push_back(item);
        }
    }
}

impl<'a, T: Copy + 'a, A: Allocator> Extend<&'a T> for VecDeque<T, A> {
    fn extend<I: IntoIterator<Item = &'a T>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        if lower > 0 {
            self.reserve(lower);
        }
        for &item in iter {
            self.push_back(item);
        }
    }
}

impl<T, A: Allocator + Default> FromIterator<T> for VecDeque<T, A> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut deq = Self::with_capacity_in(lower, A::default());
        for item in iter {
            deq.push_back(item);
        }
        deq
    }
}

impl<T: Clone, A: Allocator + Default> From<&[T]> for VecDeque<T, A> {
    fn from(slice: &[T]) -> Self {
        let mut deq = Self::with_capacity_in(slice.len(), A::default());
        deq.extend_from_slice(slice);
        deq
    }
}

impl<T, A: Allocator + Default, const N: usize> From<[T; N]> for VecDeque<T, A> {
    fn from(arr: [T; N]) -> Self {
        Self::from_array_in(arr, A::default())
    }
}

/// An iterator over the elements of a [`VecDeque`].
#[derive(Clone)]
pub struct Iter<'a, T: 'a> {
    i1: slice::Iter<'a, T>,
    i2: slice::Iter<'a, T>,
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self.i1.next() {
            Some(val) => Some(val),
            None => {
                core::mem::swap(&mut self.i1, &mut self.i2);
                self.i1.next()
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match self.i2.next_back() {
            Some(val) => Some(val),
            None => {
                core::mem::swap(&mut self.i1, &mut self.i2);
                self.i2.next_back()
            }
        }
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {
    #[inline]
    fn len(&self) -> usize {
        self.i1.len() + self.i2.len()
    }
}

impl<T> FusedIterator for Iter<'_, T> {}

/// A mutable iterator over the elements of a [`VecDeque`].
pub struct IterMut<'a, T: 'a> {
    i1: slice::IterMut<'a, T>,
    i2: slice::IterMut<'a, T>,
}

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self.i1.next() {
            Some(val) => Some(val),
            None => {
                core::mem::swap(&mut self.i1, &mut self.i2);
                self.i1.next()
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match self.i2.next_back() {
            Some(val) => Some(val),
            None => {
                core::mem::swap(&mut self.i1, &mut self.i2);
                self.i2.next_back()
            }
        }
    }
}

impl<T> ExactSizeIterator for IterMut<'_, T> {
    #[inline]
    fn len(&self) -> usize {
        self.i1.len() + self.i2.len()
    }
}

impl<T> FusedIterator for IterMut<'_, T> {}

/// An owning iterator over the elements of a [`VecDeque`].
pub struct IntoIter<T, A: Allocator = DefaultAllocator> {
    inner: VecDeque<T, A>,
}

impl<T, A: Allocator> IntoIter<T, A> {
    /// Returns the remaining items as a pair of slices.
    #[inline]
    pub fn as_slices(&self) -> (&[T], &[T]) {
        self.inner.as_slices()
    }
}

impl<T, A: Allocator> Iterator for IntoIter<T, A> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.pop_front()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.inner.len();
        (len, Some(len))
    }
}

impl<T, A: Allocator> DoubleEndedIterator for IntoIter<T, A> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.pop_back()
    }
}

impl<T, A: Allocator> ExactSizeIterator for IntoIter<T, A> {
    #[inline]
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl<T, A: Allocator> FusedIterator for IntoIter<T, A> {}

impl<T: fmt::Debug, A: Allocator> fmt::Debug for IntoIter<T, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter").field(&self.inner).finish()
    }
}

impl<T, A: Allocator> IntoIterator for VecDeque<T, A> {
    type Item = T;
    type IntoIter = IntoIter<T, A>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        IntoIter { inner: self }
    }
}

impl<'a, T, A: Allocator> IntoIterator for &'a VecDeque<T, A> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T, A: Allocator> IntoIterator for &'a mut VecDeque<T, A> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// A draining iterator for [`VecDeque`].
pub struct Drain<'a, T: 'a, A: Allocator = DefaultAllocator> {
    deq: NonNull<VecDeque<T, A>>,
    start: usize,
    idx: usize,
    end: usize,
    tail_start: usize,
    tail_len: usize,
    _marker: PhantomData<&'a mut VecDeque<T, A>>,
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
        let deq = unsafe { self.deq.as_ref() };
        let phys = deq.to_physical_idx(self.idx);
        let val = unsafe { ptr::read(deq.ptr.as_ptr().add(phys)) };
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
        let deq = unsafe { self.deq.as_ref() };
        let phys = deq.to_physical_idx(self.end);
        Some(unsafe { ptr::read(deq.ptr.as_ptr().add(phys)) })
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
                        let d = self.0.deq.as_mut();
                        if self.0.start == 0 {
                            d.head = d.to_physical_idx(self.0.tail_start);
                        } else if !is_zst::<T>() {
                            let base = d.ptr.as_ptr();
                            for i in 0..self.0.tail_len {
                                let src = d.to_physical_idx(self.0.tail_start + i);
                                let dst = d.to_physical_idx(self.0.start + i);
                                ptr::copy(base.add(src), base.add(dst), 1);
                            }
                        }
                        d.len = self.0.start + self.0.tail_len;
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
                let d = guard.0.deq.as_ref();
                let base = d.ptr.as_ptr();
                if is_zst::<T>() {
                    ptr::drop_in_place(ptr::slice_from_raw_parts_mut(base, rem));
                } else {
                    for i in 0..rem {
                        let phys = d.to_physical_idx(drop_start + i);
                        ptr::drop_in_place(base.add(phys));
                    }
                }
            }
        }
    }
}

/// Creates a [`VecDeque`] containing the arguments.
#[macro_export]
macro_rules! vecdeque {
    () => {
        $crate::vec::VecDeque::new()
    };
    ($elem:expr; $n:expr) => {
        $crate::vec::VecDeque::from_elem($elem, $n)
    };
    ($($x:expr),+ $(,)?) => {
        $crate::vec::VecDeque::from_array([$($x),+])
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

    use super::*;

    struct BumpAlloc {
        buf: core::cell::UnsafeCell<[u8; 8192]>,
        offset: Cell<usize>,
        alloc_count: Cell<usize>,
        dealloc_count: Cell<usize>,
        fail_after: Cell<usize>,
    }

    impl BumpAlloc {
        const fn new(fail_after: usize) -> Self {
            Self {
                buf: core::cell::UnsafeCell::new([0u8; 8192]),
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
            if new_off > 8192 {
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
    fn push_pop_front_back_wrap_and_grow() {
        let alloc = BumpAlloc::new(usize::MAX);
        let drops = AtomicUsize::new(0);
        {
            let mut d = VecDeque::new_in(&alloc);
            assert!(d.is_empty());
            assert_eq!(d.capacity(), 0);
            assert_eq!(alloc.alloc_count.get(), 0);

            for i in 0..5 {
                d.push_back(DropTrack { val: i, drops: &drops });
            }
            assert_eq!(d.pop_front().unwrap().val, 0);
            assert_eq!(d.pop_front().unwrap().val, 1);

            // Push front and back so the ring wraps, then force multiple growths.
            d.push_front(DropTrack { val: 100, drops: &drops });
            d.push_front(DropTrack { val: 101, drops: &drops });
            for i in 5..25 {
                d.push_back(DropTrack { val: i, drops: &drops });
            }

            assert_eq!(d.front().unwrap().val, 101);
            assert_eq!(d.back().unwrap().val, 24);
            assert_eq!(d.len(), 25);
            assert_eq!(d.pop_front().unwrap().val, 101);
            assert_eq!(d.pop_front().unwrap().val, 100);
            for expected in 2..25 {
                assert_eq!(d.pop_front().unwrap().val, expected);
            }
            assert!(d.is_empty());
        }
        assert_eq!(drops.load(Ordering::Relaxed), 27);
        assert_eq!(alloc.alloc_count.get(), alloc.dealloc_count.get());
    }

    #[test]
    fn make_contiguous_insert_remove_swap_and_shrink() {
        let alloc = BumpAlloc::new(usize::MAX);
        let mut d = VecDeque::with_capacity_in(8, &alloc);
        for x in 0..6 {
            d.push_back(x);
        }
        assert_eq!(d.pop_front(), Some(0));
        assert_eq!(d.pop_front(), Some(1));
        d.push_back(6);
        d.push_back(7);
        d.push_back(8);
        assert_eq!(d.as_slices(), (&[2, 3, 4, 5, 6, 7][..], &[8][..]));

        assert_eq!(d.make_contiguous(), &[2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(d.as_slices().1, &[]);

        d.insert(1, 99);
        d.insert(d.len() - 1, 77);
        assert_eq!(d.make_contiguous(), &[2, 99, 3, 4, 5, 6, 7, 77, 8]);

        assert_eq!(d.remove(1), Some(99));
        assert_eq!(d.remove(d.len() - 2), Some(77));
        assert_eq!(d.make_contiguous(), &[2, 3, 4, 5, 6, 7, 8]);

        assert_eq!(d.swap_remove_front(2), Some(4));
        assert_eq!(d.swap_remove_back(2), Some(2));
        d.shrink_to(0);
        assert!(d.capacity() >= d.len());
    }

    #[test]
    fn drain_retain_split_rotate_and_zst() {
        let alloc = BumpAlloc::new(usize::MAX);
        let drops = AtomicUsize::new(0);
        {
            let mut d = VecDeque::new_in(&alloc);
            for i in 0..8 {
                d.push_back(DropTrack { val: i, drops: &drops });
            }
            d.pop_front();
            d.pop_front();
            d.push_back(DropTrack { val: 8, drops: &drops });
            d.push_back(DropTrack { val: 9, drops: &drops });
            {
                let mut dr = d.drain(2..5);
                assert_eq!(dr.next().unwrap().val, 4);
                assert_eq!(dr.next_back().unwrap().val, 6);
            }
            assert_eq!(drops.load(Ordering::Relaxed), 5);
            assert_eq!(d.len(), 5);
            assert_eq!(d[0].val, 2);
            assert_eq!(d[1].val, 3);
            assert_eq!(d[2].val, 7);
            assert_eq!(d[3].val, 8);
            assert_eq!(d[4].val, 9);

            d.retain(|x| x.val % 2 == 1);
            assert_eq!(d.len(), 3);
            assert_eq!(d[0].val, 3);
            assert_eq!(d[1].val, 7);
            assert_eq!(d[2].val, 9);

            let right = d.split_off(1);
            assert_eq!(d.len(), 1);
            assert_eq!(right.len(), 2);
            assert_eq!(right[0].val, 7);
            assert_eq!(right[1].val, 9);
        }
        assert_eq!(drops.load(Ordering::Relaxed), 10);
        assert_eq!(alloc.alloc_count.get(), alloc.dealloc_count.get());

        // ZSTs should never allocate
        let zst_alloc = BumpAlloc::new(0);
        let mut zd = VecDeque::<(), &BumpAlloc>::new_in(&zst_alloc);
        assert_eq!(zd.capacity(), usize::MAX);
        for _ in 0..50 {
            zd.push_front(());
            zd.push_back(());
        }
        assert_eq!(zd.len(), 100);
        assert_eq!(zst_alloc.alloc_count.get(), 0);
        assert_eq!(zd.into_iter().count(), 100);
    }

    #[test]
    fn try_push_oom_and_rotate() {
        let alloc = BumpAlloc::new(1);
        let mut d = VecDeque::new_in(&alloc);
        d.push_back(1);
        d.push_back(2);
        let cap = d.capacity();
        while d.len() < cap {
            assert!(d.push_back_within_capacity(3).is_ok());
        }
        assert_eq!(d.push_back_within_capacity(99), Err(99));
        assert_eq!(d.push_front_within_capacity(88), Err(88));
        assert_eq!(d.try_push_back(77), Err(77));
        assert_eq!(d.try_push_front(66), Err(66));

        d.rotate_left(1);
        assert_eq!(d[0], 2);
        assert_eq!(d[cap - 1], 1);
        d.rotate_right(1);
        assert_eq!(d[0], 1);
        assert_eq!(d[1], 2);
    }
}
