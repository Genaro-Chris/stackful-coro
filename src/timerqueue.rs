use core::{
    cmp::Ordering,
    ops::FnOnce,
    option::Option::{self, None, Some},
    time::Duration,
};

use crate::{
    fnimpl::FnImpl,
    pq::PriorityQueue,
    time::{CLOCKFREQ_PER_MICRO_SEC, ms_to_cycle, now},
};

const NS: u64 = 1u64 << 63;

// ------------------------------------------------------------------
// Timer queue
// ------------------------------------------------------------------

struct Entry<F = fn(())> {
    callback: FnImpl<F>,
    deadline: u64,
    id: u64,
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.deadline
            .cmp(&other.deadline)
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline && self.id == other.id
    }
}

impl Eq for Entry {}

pub struct TimerQueue {
    entries: PriorityQueue<Entry>,
    next_id: u64,
    tsc_hz: u64,
}

impl TimerQueue {
    pub fn new() -> Self {
        Self {
            entries: PriorityQueue::new_lt(),
            next_id: 1,
            tsc_hz: *CLOCKFREQ_PER_MICRO_SEC,
        }
    }

    #[inline]
    pub fn tsc_hz(&self) -> u64 {
        self.tsc_hz
    }

    // ---------- scheduling ----------

    fn schedule_cycle<F>(&mut self, delay_cycles: u64, f: F) -> u64
    where
        F: FnOnce(),
    {
        let cb = FnImpl::from(move |_| f());
        let deadline = now().wrapping_add(delay_cycles);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }

        // Keep sorted by ascending deadline
        self.entries.push(Entry {
            callback: cb,
            deadline,
            id,
        });
        id
    }

    pub fn schedule<F>(&mut self, delay: Duration, f: F) -> Option<u64>
    where
        F: FnOnce(),
    {
        if self.tsc_hz == 0 {
            return None;
        }
        let cycles = ms_to_cycle(delay.as_nanos());
        Some(self.schedule_cycle(cycles, f))
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        if id == 0 {
            return false;
        }
        self.entries.pop_when(move |entry| entry.id == id).is_some()
    }

    pub fn poll(&mut self) {
        if self.entries.len() == 0 {
            return;
        }

        let Some(entry) = self.entries.pop() else {
            return;
        };

        let now = now();

        if now.wrapping_sub(entry.deadline) >= NS {
            // The earliest timer is still in the future; keep it queued.
            self.entries.push(entry);
            return;
        }

        entry.callback.call_func(());
    }

    #[inline]
    pub fn next_deadline(&self) -> Option<u64> {
        self.entries.top().map(|e| e.deadline)
    }

    #[inline]
    pub fn cycles_until_next(&self) -> u64 {
        self.next_deadline()
            .map_or(u64::MAX, |d| d.wrapping_sub(now()))
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.len() == 0
    }
}