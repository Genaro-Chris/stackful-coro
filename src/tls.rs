/// # Thread-Local Storage (TLS)
///
/// Implements per-thread storage using the x86_64 `fs` segment register and
/// `arch_prctl(ARCH_SET_FS)`. Each thread has its own `TlsBlock` allocated on
/// the heap and pointed to by `fs:0`. A global atomic slot counter gives each
/// `ThreadLocal<T>` a unique index into that block.
///
/// ## Usage
///
/// ```
/// static COUNTER: ThreadLocal<u64> = ThreadLocal::new();
///
/// // At thread start (main thread or child thread entry):
/// tls_init();
///
/// COUNTER.set(42);
/// COUNTER.with(|v| { /* v == &42 */ });
/// COUNTER.with_mut(|v| *v += 1);
/// let val = COUNTER.take(); // Some(43)
///
/// // At thread exit (called automatically by run_thread):
/// tls_destroy();
/// ```
use core::{
    alloc::{Allocator, Layout},
    arch::asm,
    cell::UnsafeCell,
    marker::PhantomData,
    ptr::{NonNull, drop_in_place, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::allocator::ALLOCATOR;

// ── arch_prctl codes ────────────────────────────────────────────────────────

const ARCH_SET_FS: i64 = 0x1002;
const ARCH_GET_FS: i64 = 0x1003;

// ── TLS block ───────────────────────────────────────────────────────────────

/// Maximum number of distinct `ThreadLocal<T>` objects supported.
const MAX_TLS_SLOTS: usize = 256;

struct TlsData {
    data: *mut (),
    drop_fn: unsafe fn(*mut ()),
}

impl TlsData {
    const fn new(data: *mut (), drop_fn: unsafe fn(*mut ())) -> Self {
        Self { data, drop_fn }
    }
}

/// Per-thread control block. The **first field must be a self-pointer** at
/// offset 0 so that `mov rax, fs:0` reads the block address — this is the
/// canonical ELF TLS ABI convention used by glibc and musl.
#[repr(C, align(16))]
struct TlsBlock {
    /// `fs:0` must equal the address of this block itself.
    self_ptr: *mut TlsBlock,

    /// Saved value of the actual `fs` base before this block was installed.
    /// This is per-thread, so it must never be stored in a global.
    old_fs: usize,

    /// Length of tls object initialized
    len: usize,

    /// Raw heap pointers to each slot's value (null = not set).
    slots: [Option<TlsData>; MAX_TLS_SLOTS],
}

// ── Global slot counter ──────────────────────────────────────────────────────

/// Monotonically incremented by each new `ThreadLocal<T>` to claim a unique
/// slot index inside every thread's `TlsBlock`.
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

// ── Low-level fs register helpers ────────────────────────────────────────────

/// Point the current thread's `fs` base at `addr` via `arch_prctl(ARCH_SET_FS)`.
unsafe fn set_fs_base(addr: usize) {
    crate::syscall!(
        crate::syscallconstants::SyscallConstants::arch_prctl,
        ARCH_SET_FS,
        addr as i64
    );
}

/// Read `fs:0` to retrieve the current thread's `TlsBlock` pointer.
/// Returns null if `fs` has not been set up yet.
#[inline(always)]
extern "C" fn current_block() -> *mut TlsBlock {
    let ptr: *mut TlsBlock;
    // SAFETY: reads from `fs:0` which holds our self-pointer after `tls_init`.
    unsafe {
        asm!(
            "mov {0}, fs:0",
            out(reg) ptr,
            options(nostack, preserves_flags, readonly),
        );
    }
    ptr
}

/// Read the actual arch_prctl fs base, not the memory value stored at fs:0.
unsafe fn get_fs_base() -> usize {
    let mut addr: usize = 0;
    crate::syscall!(
        crate::syscallconstants::SyscallConstants::arch_prctl,
        ARCH_GET_FS,
        &raw mut addr as usize as i64
    );
    addr
}

// ── Public lifecycle ─────────────────────────────────────────────────────────

/// Allocate and install a `TlsBlock` for the **calling thread**.
///
/// Must be called exactly once per thread before any `ThreadLocal` value is
/// accessed. For child threads spawned with `Thread::new`, this is called
/// automatically inside `run_thread`.
pub fn tls_init() {
    let block: *mut TlsBlock = {
        ALLOCATOR
            .allocate(Layout::new::<TlsBlock>())
            .unwrap()
            .as_ptr()
            .cast()
    };
    assert!(!block.is_null(), "tls_init: allocation failed");

    unsafe {
        let old_fs = if cfg!(target_os = "linux") {
            get_fs_base()
        } else {
            0
        };

        (*block).self_ptr = block;
        (*block).old_fs = old_fs;
        for i in 0..MAX_TLS_SLOTS {
            (*block).slots[i] = None;
        }
        set_fs_base(block as usize);
    }
}

/// Drop all live thread-local values, free their heap storage, then free the
/// `TlsBlock` for the **calling thread**.
///
/// Must be called once before the thread exits. For child threads spawned with
/// `Thread::new`, this is called automatically inside `run_thread`.
pub fn tls_destroy() {
    let block = current_block();
    if block.is_null() {
        return;
    }
    unsafe {
        let mut_block = &mut (*block);

        let old_fs = mut_block.old_fs;

        let iterator = mut_block.slots.iter_mut().take(mut_block.len);

        for item in iterator {
            if let Some(item) = item {
                (item.drop_fn)(item.data);
            }
            item.take();
        }
        ALLOCATOR.deallocate(
            NonNull::new_unchecked(block.cast()),
            Layout::new::<TlsBlock>(),
        );

        set_fs_base(old_fs);
    }
}

// ── ThreadLocal<T> ──────────────────────────────────────────────────────────

/// A key into per-thread storage of type `T`.
///
/// Declare as a `static` to share the *key* globally while each thread holds
/// its own private *value*. The slot index is allocated lazily on the first
/// access (using a CAS on an atomic sentinel) so that construction is `const`.
///
/// # Invariants
/// - `T: Send` — the value crosses into a different thread from the one that
///   set it (the key is global; the thread that reads it is *not* the creating
///   thread).
/// - The TLS block must have been initialized with [`tls_init`] before calling
///   any method that reads or writes a value.
pub struct ThreadLocal<T> {
    /// `UNSET_SLOT` until the first call to `slot()`.
    slot: AtomicUsize,
    // `UnsafeCell` acknowledges interior mutability; PhantomData carries the type.
    _marker: PhantomData<UnsafeCell<T>>,
}

const UNSET_SLOT: usize = usize::MAX;

// SAFETY: The value lives in the TLS block, which is per-thread. The key
// itself contains no per-thread state and may be shared freely.
unsafe impl<T: Send> Send for ThreadLocal<T> {}
unsafe impl<T: Send> Sync for ThreadLocal<T> {}

impl<T> ThreadLocal<T> {
    // ── Construction ────────────────────────────────────────────────────────

    /// Create a new `ThreadLocal` key. Cheap: no syscall, no allocation.
    ///
    /// Slot assignment is deferred to the first access.
    pub const fn new() -> Self {
        Self {
            slot: AtomicUsize::new(UNSET_SLOT),
            _marker: PhantomData,
        }
    }

    // ── Core helpers ────────────────────────────────────────────────────────

    /// Return (and lazily assign) the slot index for this key.
    fn slot(&self) -> usize {
        let s = self.slot.load(Ordering::Acquire);
        if s != UNSET_SLOT {
            return s;
        }

        // Claim the next available slot.
        let new_slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
        assert!(
            new_slot < MAX_TLS_SLOTS,
            "ThreadLocal: slot limit ({}) exceeded",
            MAX_TLS_SLOTS
        );

        // Try to publish. If another thread raced and won, release our slot
        // index back and use theirs.
        match self
            .slot
            .compare_exchange(UNSET_SLOT, new_slot, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => new_slot,
            Err(existing) => {
                // Give the wasted index back so the counter stays tight.
                NEXT_SLOT.fetch_sub(1, Ordering::Relaxed);
                existing
            }
        }
    }

    /// Raw pointer to the slot inside the current thread's block.
    /// Returns null when either the block or the slot is unset.
    #[inline]
    fn slot_ptr(&self) -> *mut *mut () {
        let block = current_block();
        if block.is_null() {
            return null_mut();
        }
        // SAFETY: slot index is < MAX_TLS_SLOTS (asserted in `slot()`).
        unsafe {
            let Some(ref mut tls_data) = (*block).slots[self.slot()] else {
                return null_mut();
            };
            &raw mut tls_data.data
        }
    }

    // ── Public API ──────────────────────────────────────────────────────────

    /// Return `true` if the calling thread has set a value for this key.
    pub fn is_set(&self) -> bool {
        let ptr = self.slot_ptr();
        !ptr.is_null() && unsafe { !(*ptr).is_null() }
    }

    /// Store `value` for the calling thread, replacing and dropping any
    /// existing value.
    ///
    /// # Panics
    /// Panics if `tls_init()` has not been called for this thread.
    pub fn set(&self, value: T) {
        let block = current_block();
        assert!(
            !block.is_null(),
            "ThreadLocal::set — tls_init() not called for this thread"
        );
        let slot = self.slot();

        unsafe {
            (*block).len += 1;
            let storage: *mut T = ALLOCATOR
                .allocate(Layout::new::<T>())
                .unwrap()
                .as_ptr()
                .cast();
            assert!(!storage.is_null(), "ThreadLocal::set — allocation failed");
            storage.write(value);

            let new_val = TlsData::new(storage.cast(), |ptr| {
                drop_in_place(ptr.cast::<T>());
                ALLOCATOR.deallocate(NonNull::new_unchecked(ptr.cast()), Layout::new::<T>());
            });

            let Some(existing) = (*block).slots[slot].replace(new_val) else {
                return;
            };
            (existing.drop_fn)(existing.data);
        }
    }

    /// Borrow the calling thread's value.
    ///
    /// Returns `None` when either `tls_init()` was not called or no value has
    /// been set yet.
    pub fn get(&self) -> Option<&T> {
        unsafe {
            let Some(ptr) = &current_block().as_ref()?.slots[self.slot()] else {
                return None;
            };
            Some(&*ptr.data.cast::<T>())
        }
    }

    /// Mutably borrow the calling thread's value.
    ///
    /// Returns `None` when either `tls_init()` was not called or no value has
    /// been set yet.
    #[allow(clippy::mut_from_ref)]
    pub fn get_mut(&self) -> Option<&mut T> {
        unsafe {
            let Some(ptr) = &mut current_block().as_mut()?.slots[self.slot()] else {
                return None;
            };
            Some(&mut *ptr.data.cast::<T>())
        }
    }

    /// Borrow the calling thread's value via a closure.
    pub fn optional_with<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&T) -> R,
    {
        Some(f(self.get()?))
    }

    /// Mutably borrow the calling thread's value via a closure.
    pub fn optional_with_mut<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut T) -> R,
    {
        Some(f(self.get_mut()?))
    }

    /// Borrow the calling thread's value via a closure.
    ///
    /// # Panics
    /// Panics if the value has not been set.
    pub fn with<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&T) -> R,
    {
        f(self
            .get()
            .expect("ThreadLocal::with — value not set for this thread"))
    }

    /// Mutably borrow the calling thread's value via a closure.
    ///
    /// # Panics
    /// Panics if the value has not been set.
    pub fn with_mut<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut T) -> R,
    {
        f(self
            .get_mut()
            .expect("ThreadLocal::with_mut — value not set for this thread"))
    }

    /// Remove and return the calling thread's value, leaving the slot empty.
    ///
    /// The returned value is **moved out** — its destructor is *not* called by
    /// the TLS machinery; you own it now.
    pub fn take(&self) -> Option<T> {
        let block = current_block();
        if block.is_null() {
            return None;
        }
        let slot = self.slot();
        unsafe {
            let ptr = (*block).slots[slot].take()?;
            (*block).len -= 1;

            // Move the value out (caller is responsible for dropping it).
            let value = ptr.data.cast::<T>().read();
            ALLOCATOR.deallocate(NonNull::new_unchecked(ptr.data.cast()), Layout::new::<T>());
            Some(value)
        }
    }

    /// Replace the value with `new`, returning the old one (if any).
    pub fn replace(&self, new: T) -> Option<T> {
        let block = current_block();
        if block.is_null() {
            self.set(new);
            return None;
        }
        let slot = self.slot();
        unsafe {
            let storage: *mut T = ALLOCATOR
                .allocate(Layout::new::<T>())
                .unwrap()
                .as_ptr()
                .cast();
            assert!(!storage.is_null(), "ThreadLocal::set — allocation failed");
            storage.write(new);

            let new_val = TlsData::new(storage.cast(), |ptr| {
                drop_in_place(ptr.cast::<T>());
                ALLOCATOR.deallocate(NonNull::new_unchecked(ptr.cast()), Layout::new::<T>());
            });

            let old_val = (*block).slots[slot].replace(new_val)?;

            let old_value = Some(old_val.data.cast::<T>().read());

            ALLOCATOR.deallocate(
                NonNull::new_unchecked(old_val.data.cast()),
                Layout::new::<T>(),
            );

            old_value
        }
    }
}

// ── Convenience macro ────────────────────────────────────────────────────────

/// Declare one or more `static` `ThreadLocal` variables.
///
/// ```
/// tls_local! {
///     static STEP:    u32;
///     static MESSAGE: u64;
/// }
/// ```
#[macro_export]
macro_rules! tls_local {
    ( $( static $name:ident : $ty:ty ; )* ) => {
        $(
            static $name: $crate::tls::ThreadLocal<$ty> =
                $crate::tls::ThreadLocal::new();
        )*
    };
}
