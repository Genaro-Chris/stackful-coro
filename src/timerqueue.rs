use core::cmp::Ordering;

use crate::{
    pq::PriorityQueue,
    time::{CLOCKFREQ_PER_MICRO_SEC, now},
};

const NS: u64 = 1u64 << 63;

struct TimerEntry<T> {
    value: T,
    deadline: u64,
    id: u64,
}

impl<T> Ord for TimerEntry<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.deadline
            .cmp(&other.deadline)
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl<T> PartialOrd for TimerEntry<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> PartialEq for TimerEntry<T> {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline && self.id == other.id
    }
}

impl<T> Eq for TimerEntry<T> {}

pub struct TimerQueue<T> {
    entries: PriorityQueue<TimerEntry<T>>,
    next_id: u64,
    tsc_hz: u64,
}

impl<T> TimerQueue<T> {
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

    pub fn schedule(&mut self, deadline: u64, value: T) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }

        self.entries.push(TimerEntry {
            value,
            deadline,
            id,
        });
        id
    }

    pub fn cancel(&mut self, id: u64) -> Option<T> {
        self.entries
            .pop_when(|entry| entry.id == id)
            .map(|entry| entry.value)
    }

    pub fn pop_when(&mut self, condition: impl Fn(&T) -> bool) -> Option<T> {
        self.entries
            .pop_when(|entry| condition(&entry.value))
            .map(|entry| entry.value)
    }

    pub fn pop_expired(&mut self) -> Option<T> {
        let entry = self.entries.top()?;
        let now_value = now();
        if now_value.wrapping_sub(entry.deadline) >= NS {
            return None;
        }

        self.entries.pop().map(|entry| entry.value)
    }

    #[inline]
    pub fn top(&self) -> Option<&T> {
        self.entries.top().map(|entry| &entry.value)
    }

    #[inline]
    pub fn next_deadline(&self) -> Option<u64> {
        self.entries.top().map(|entry| entry.deadline)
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