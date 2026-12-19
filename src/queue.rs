#![allow(unexpected_cfgs)]

use core::{
    alloc::{Allocator, Layout},
    mem,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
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
    crate::allocator::HeapAllocator {}
}

/// A lock-free queue with optional bounded capacity.
///
/// A capacity of zero means unbounded. Nodes are retained until the queue is
/// dropped, avoiding reclamation races. Concurrent removals require `T: Send`.
pub struct LockFreeQueue<T, A: Allocator = DefaultAllocator> {
    head: AtomicPtr<Node<T>>,
    tail: AtomicPtr<Node<T>>,
    allocations: AtomicPtr<Node<T>>,
    count: AtomicUsize,
    max_capacity: usize,
    alloc: A,
}

struct Node<T> {
    value: mem::MaybeUninit<T>,
    has_value: AtomicBool,
    next: AtomicPtr<Node<T>>,
    allocation_next: *mut Node<T>,
}

unsafe impl<T: Send> Send for LockFreeQueue<T> {}
unsafe impl<T: Send> Sync for LockFreeQueue<T> {}

impl<T> Node<T> {
    fn new_sentinel<A: Allocator>(alloc: &A) -> *mut Self {
        Self::allocate(alloc, mem::MaybeUninit::uninit(), false)
    }

    fn new_value<A: Allocator>(alloc: &A, value: T) -> *mut Self {
        Self::allocate(alloc, mem::MaybeUninit::new(value), true)
    }

    fn allocate<A: Allocator>(alloc: &A, value: mem::MaybeUninit<T>, has_value: bool) -> *mut Self {
        let layout = Layout::new::<Self>();
        // SAFETY: the allocator returns storage suitable for this layout.
        let raw = alloc.allocate(layout).unwrap().as_ptr().cast::<Self>();
        if raw.is_null() {
            panic!("failed to allocate LockFreeQueue node");
        }

        // SAFETY: `raw` points to a fresh allocation of `layout`.
        unsafe {
            raw.write(Self {
                value,
                has_value: AtomicBool::new(has_value),
                next: AtomicPtr::new(ptr::null_mut()),
                allocation_next: ptr::null_mut(),
            });
        }
        raw
    }

    /// Takes the value after the caller has atomically claimed this node.
    unsafe fn take_value(&self) -> T {
        // SAFETY: `has_value`'s successful true-to-false transition grants
        // exactly one caller access to the initialized value.
        unsafe { self.value.as_ptr().read() }
    }
}

impl<T> Drop for Node<T> {
    fn drop(&mut self) {
        if self.has_value.load(Ordering::Relaxed) {
            // SAFETY: a true flag means the value is still initialized and
            // queue destruction has exclusive access to this node.
            unsafe { self.value.assume_init_drop() };
        }
    }
}

impl<T> LockFreeQueue<T, DefaultAllocator> {
    /// Creates an unbounded queue.
    pub fn new() -> Self {
        Self::with_capacity(0)
    }

    /// Creates a queue with the specified capacity. A capacity of zero is
    /// unbounded.
    pub fn with_capacity(capacity: usize) -> Self {
        let sentinel = Node::new_sentinel(&default_allocator());
        Self {
            head: AtomicPtr::new(sentinel),
            tail: AtomicPtr::new(sentinel),
            allocations: AtomicPtr::new(sentinel),
            count: AtomicUsize::new(0),
            max_capacity: capacity,
            alloc: default_allocator(),
        }
    }
}

impl<T, A: Allocator> LockFreeQueue<T, A> {
    /// Creates an unbounded queue.
    pub fn new_in(alloc: A) -> Self {
        Self::with_capacity_in(alloc, 0)
    }

    /// Creates a queue with the specified capacity. A capacity of zero is
    /// unbounded.
    pub fn with_capacity_in(alloc: A, capacity: usize) -> Self {
        let sentinel = Node::new_sentinel(&alloc);
        Self {
            head: AtomicPtr::new(sentinel),
            tail: AtomicPtr::new(sentinel),
            allocations: AtomicPtr::new(sentinel),
            count: AtomicUsize::new(0),
            max_capacity: capacity,
            alloc,
        }
    }
}

impl<T, A: Allocator> LockFreeQueue<T, A> {
    fn reserve_slot(&self) -> bool {
        let mut current = self.count.load(Ordering::Relaxed);
        loop {
            if (self.max_capacity != 0 && current >= self.max_capacity) || current == usize::MAX {
                return false;
            }
            match self.count.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    fn retain_node(&self, node: *mut Node<T>) {
        let mut current = self.allocations.load(Ordering::Relaxed);
        loop {
            // This node is not yet reachable from the allocation list, so this
            // write is exclusive. The successful CAS publishes it.
            unsafe { (*node).allocation_next = current };
            match self.allocations.compare_exchange_weak(
                current,
                node,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }

    /// Inserts `value`, returning `false` if a bounded queue is full.
    pub fn enqueue(&self, value: T) -> bool {
        if !self.reserve_slot() {
            return false;
        }

        let node = Node::new_value(&self.alloc, value);
        self.retain_node(node);

        loop {
            let current_tail = self.tail.load(Ordering::Acquire);
            // SAFETY: queue nodes remain allocated until exclusive destruction.
            let next = unsafe { (*current_tail).next.load(Ordering::Acquire) };
            if current_tail != self.tail.load(Ordering::Acquire) {
                continue;
            }

            if next.is_null() {
                // SAFETY: `current_tail` is a live node in this queue.
                let linked = unsafe {
                    (*current_tail).next.compare_exchange_weak(
                        ptr::null_mut(),
                        node,
                        Ordering::Release,
                        Ordering::Relaxed,
                    )
                };
                if linked.is_ok() {
                    let _ = self.tail.compare_exchange_weak(
                        current_tail,
                        node,
                        Ordering::Release,
                        Ordering::Relaxed,
                    );
                    return true;
                }
            } else {
                let _ = self.tail.compare_exchange_weak(
                    current_tail,
                    next,
                    Ordering::Release,
                    Ordering::Relaxed,
                );
            }
        }
    }

    /// Removes and returns the first value, or `None` when the queue is empty.
    pub fn dequeue_front(&self) -> Option<T> {
        loop {
            let current_head = self.head.load(Ordering::Acquire);
            let current_tail = self.tail.load(Ordering::Acquire);
            // SAFETY: queue nodes remain allocated until exclusive destruction.
            let next = unsafe { (*current_head).next.load(Ordering::Acquire) };

            if current_head != self.head.load(Ordering::Acquire) {
                continue;
            }

            if current_head == current_tail {
                if next.is_null() {
                    return None;
                }
                let _ = self.tail.compare_exchange_weak(
                    current_tail,
                    next,
                    Ordering::Release,
                    Ordering::Relaxed,
                );
                continue;
            }

            // SAFETY: `next` is non-null because the head differs from the tail
            // or a concurrent enqueue has linked a node.
            let next_node = unsafe { &*next };
            if !next_node.has_value.load(Ordering::Acquire) {
                let _ = self.head.compare_exchange_weak(
                    current_head,
                    next,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                continue;
            }

            if next_node
                .has_value
                .compare_exchange(true, false, Ordering::AcqRel, Ordering::Relaxed)
                .is_err()
            {
                continue;
            }

            // SAFETY: the successful CAS above uniquely claims this node's value.
            let value = unsafe { next_node.take_value() };
            self.count.fetch_sub(1, Ordering::AcqRel);
            let _ = self.head.compare_exchange_weak(
                current_head,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            );
            return Some(value);
        }
    }

    /// Removes and returns the last value, or `None` when the queue is empty.
    pub fn dequeue_back(&self) -> Option<T> {
        loop {
            let mut current = self.head.load(Ordering::Acquire);
            let mut last_live = ptr::null_mut();

            loop {
                // SAFETY: queue nodes remain allocated until exclusive destruction.
                let next = unsafe { (*current).next.load(Ordering::Acquire) };
                if next.is_null() {
                    break;
                }
                // SAFETY: `next` was loaded from a live node's link.
                if unsafe { (*next).has_value.load(Ordering::Acquire) } {
                    last_live = next;
                }
                current = next;
            }

            if last_live.is_null() {
                return None;
            }

            // SAFETY: `last_live` is a node retained by the queue.
            let node = unsafe { &*last_live };
            if node
                .has_value
                .compare_exchange(true, false, Ordering::AcqRel, Ordering::Relaxed)
                .is_err()
            {
                continue;
            }

            // SAFETY: the successful CAS above uniquely claims this node's value.
            let value = unsafe { node.take_value() };
            self.count.fetch_sub(1, Ordering::AcqRel);
            return Some(value);
        }
    }

    /// Removes and returns the first value. Equivalent to `dequeue_front()`.
    pub fn dequeue(&self) -> Option<T> {
        self.dequeue_front()
    }

    pub fn pop_front(&self) -> Option<T> {
        self.dequeue_front()
    }

    pub fn pop_back(&self) -> Option<T> {
        self.dequeue_back()
    }

    pub fn clear(&self) {
        while let Some(value) = self.dequeue_front() {
            drop(value);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count.load(Ordering::Acquire) == 0
    }

    pub fn len(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }
}

impl<T> Default for LockFreeQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, A: Allocator> Drop for LockFreeQueue<T, A> {
    fn drop(&mut self) {
        let layout = Layout::new::<Node<T>>();
        let mut node = self.allocations.load(Ordering::Relaxed);
        while !node.is_null() {
            // SAFETY: destruction requires that no other thread is using the queue.
            unsafe {
                let next = (*node).allocation_next;
                ptr::drop_in_place(node);
                self.alloc
                    .deallocate(NonNull::new_unchecked(node.cast()), layout);
                node = next;
            }
        }
    }
}
