use core::sync::atomic::{AtomicUsize, Ordering};

#[derive(PartialEq, Eq)]
pub(crate) enum FiberState {
    Available,
    Running,
    Sleeping,
    Suspended,
    Finished,
}

static ATOMIC_COUNTER: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FiberID {
    pub(crate) id: usize,
}

impl FiberID {
    pub(crate) fn new() -> Self {
        Self {
            id: ATOMIC_COUNTER.fetch_add(1, Ordering::SeqCst),
        }
    }

    pub(crate) fn new_without(id: usize) -> Self {
        Self { id }
    }
}

/// Ordering: higher discriminant = higher priority (used by the ready-queue max-heap).
/// `High` outranks `Medium` outranks `UserInitiated` outranks `Utility`
/// outranks `Low` outranks `Background`.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(crate) struct FiberPriority(u8);

impl FiberPriority {
    pub(crate) const BACKGROUND: Self = Self(0x09);
    pub(crate) const LOW: Self = Self(0x11);
    pub(crate) const UTILITY: Self = Self(0x11);
    pub(crate) const MEDIUM: Self = Self(0x15);
    pub(crate) const USER_INITIATED: Self = Self(0x19);
    pub(crate) const HIGH: Self = Self(0x19);
}

impl Default for FiberPriority {
    fn default() -> Self {
        Self::MEDIUM
    }
}

#[repr(transparent)]
struct FiberKind(i32);

impl FiberKind {
    const TASK: Self = Self(0);
}

#[derive(Default)]
#[repr(transparent)]
pub struct FiberFlags {
    bits: i32,
}

impl FiberFlags {
    fn get_kind(&self) -> FiberKind {
        FiberKind(self.bits & 0xFF)
    }

    fn set_kind(&mut self, kind: FiberKind) {
        self.bits = (self.bits & !0xFF) | kind.0
    }

    fn get_task_priority(&self) -> Option<FiberPriority> {
        let value = ((self.bits & 0xFF00) as isize) >> 8;

        if value == 0 {
            return None;
        }

        Some(FiberPriority(value as u8))
    }

    fn set_task_priority(&mut self, priority: FiberPriority) {
        self.bits = (self.bits & !0xFF00) | (((priority.0 as isize) << 8) as i32)
    }

    fn get_is_child(&self) -> bool {
        (self.bits & (1 << 24)) != 0
    }

    fn set_is_child(&mut self, val: bool) {
        if val {
            self.bits |= 1 << 24;
        } else {
            self.bits &= !(1 << 24);
        }
    }

    fn get_is_future(&self) -> bool {
        (self.bits & (1 << 25)) != 0
    }

    fn set_is_future(&mut self, val: bool) {
        if val {
            self.bits |= 1 << 25;
        } else {
            self.bits &= !(1 << 25);
        }
    }

    fn get_is_grp_child(&self) -> bool {
        (self.bits & (1 << 26)) != 0
    }

    fn set_is_grp_child(&mut self, val: bool) {
        if val {
            self.bits |= 1 << 26;
        } else {
            self.bits &= !(1 << 26);
        }
    }

    fn get_is_continuing_async_fiber(&self) -> bool {
        (self.bits & (1 << 27)) != 0
    }

    fn set_is_continuing_async_fiber(&mut self, val: bool) {
        if val {
            self.bits |= 1 << 27;
        } else {
            self.bits &= !(1 << 27);
        }
    }
}

fn create_task_flags(
    priority: FiberPriority,
    is_child: bool,
    copy_task_local: bool,
    inherit_context: bool,
    enqueue_task: bool,
    add_pending_grp_task: bool,
    is_discarding_task: bool,
) -> isize {
    let mut bits = 0;

    bits |= (bits & !0xFF) | (priority.0 as isize);

    if is_child {
        bits |= 1 << 8;
    }

    if copy_task_local {
        bits |= 1 << 10;
    }

    if inherit_context {
        bits |= 1 << 11;
    }

    if enqueue_task {
        bits |= 1 << 12;
    }

    if add_pending_grp_task {
        bits |= 1 << 13;
    }

    if is_discarding_task {
        bits |= 1 << 14;
    }

    bits
}
