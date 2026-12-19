use core::{cmp::Ordering, time::Duration};

use crate::{
    fiber_utils::FiberID,
    time::{cycles_to_ns, now},
    yielder::Yielder,
};

#[derive(Debug)]
pub(crate) struct SleepEntry {
    wake_tsc: u64,
    fiber_id: FiberID,
    yielder: Yielder,
}

impl SleepEntry {
    pub(crate) fn new(wake_tsc: u64, fiber_id: FiberID) -> Self {
        let yielder = Yielder::new();
        yielder.lock();
        Self {
            wake_tsc,
            fiber_id,
            yielder,
        }
    }

    pub(crate) fn lock(&self) {
        self.yielder.lock();
    }

    fn next_tsc(&self) -> u64 {
        cycles_to_ns(self.wake_tsc.saturating_sub(now()))
    }

    pub(crate) fn lock_for(&self) {
        self.yielder.lock_for(Duration::from_nanos(self.next_tsc()));
    }

    pub(crate) fn unlock(&self) {
        self.yielder.unlock();
    }

    pub(crate) fn get_wake_tsc(&self) -> u64 {
        self.wake_tsc
    }

    pub(crate) fn get_fiber_id(&self) -> FiberID {
        self.fiber_id
    }
}

impl Ord for SleepEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.wake_tsc.cmp(&other.wake_tsc)
    }
}

impl PartialOrd for SleepEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for SleepEntry {
    fn eq(&self, other: &Self) -> bool {
        self.wake_tsc == other.wake_tsc && self.fiber_id == other.fiber_id
    }
}

impl Eq for SleepEntry {}
