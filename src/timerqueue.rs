use core::{
    array::from_fn,
    ops::FnOnce,
    option::Option::{self, None, Some},
    time::Duration,
};

use crate::{
    fnimpl::FnImpl, time::{CLOCKFREQ_PER_MICRO_SEC, ms_to_cycle, now},
};

const NS: u64 = 1u64 << 63;
const MAX_TIMERS: usize = 32;

// ------------------------------------------------------------------
// Timer queue
// ------------------------------------------------------------------

struct Entry {
    callback: FnImpl<fn(())>,
    deadline: u64,
    id: u64,
}

pub struct TimerQueue {
    entries: [Option<Entry>; MAX_TIMERS],
    len: usize,
    next_id: u64,
    tsc_hz: u64,
}

impl TimerQueue {
    pub fn new() -> Self {
        Self {
            entries: from_fn(|_| None),
            len: 0,
            next_id: 1,
            tsc_hz: *CLOCKFREQ_PER_MICRO_SEC,
        }
    }

    #[inline]
    pub fn tsc_hz(&self) -> u64 {
        self.tsc_hz
    }

    // ---------- scheduling ----------

    fn schedule_cycle<F>(&mut self, delay_cycles: u64, f: F) -> Option<u64>
    where
        F: FnOnce(),
    {
        if self.len >= MAX_TIMERS {
            return None;
        }

        let cb = FnImpl::from(move |_| f());
        let deadline = now().wrapping_add(delay_cycles);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }

        // Keep sorted by ascending deadline
        let mut i = self.len;
        while i > 0 {
            let prev = self.entries[i - 1].as_ref().unwrap();
            if prev.deadline <= deadline {
                break;
            }
            self.entries[i] = self.entries[i - 1].take();
            i -= 1;
        }

        self.entries[i] = Some(Entry {
            callback: cb,
            deadline,
            id,
        });
        self.len += 1;
        Some(id)
    }

    pub fn schedule<F>(&mut self, delay: Duration, f: F) -> Option<u64>
    where
        F: FnOnce(),
    {
        if self.tsc_hz == 0 {
            return None;
        }
        let cycles = ms_to_cycle(delay.as_micros() as u64);
        self.schedule_cycle(cycles, f)
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        if id == 0 {
            return false;
        }
        for i in 0..self.len {
            if let Some(ref e) = self.entries[i]
                && e.id == id
            {
                for j in i..self.len - 1 {
                    self.entries[j] = self.entries[j + 1].take();
                }
                self.len -= 1;
                return true;
            }
        }
        false
    }

    pub fn poll(&mut self) {
        if self.len == 0 {
            return;
        }

        let Some(ref entry) = self.entries[0] else {
            return;
        };

        let now = now();

        if now.wrapping_sub(entry.deadline) >= NS {
            return;
        }

        let entry = self.entries[0].take();

        for j in 0..self.len - 1 {
            self.entries[j] = self.entries[j + 1].take();
        }
        self.len -= 1;
        self.entries[self.len].take();

        if let Some(entry) = entry {
            entry.callback.call_func(());
        }
    }

    #[inline]
    pub fn next_deadline(&self) -> Option<u64> {
        self.entries[0].as_ref().map(|e| e.deadline)
    }

    #[inline]
    pub fn cycles_until_next(&self) -> u64 {
        self.next_deadline()
            .map_or(u64::MAX, |d| d.wrapping_sub(now()))
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
