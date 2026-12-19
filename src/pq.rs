use crate::vecdeque::VecDeque;

struct CompareFn<F> {
    comp_fn: F,
}

impl<F> CompareFn<F> {
    pub const fn new(f: F) -> Self {
        Self {
            comp_fn: f,
        }
    }
}

pub struct PriorityQueue<T, F = fn(&T, &T) -> bool> {
    storage: VecDeque<T>,
    compare_fn: CompareFn<F>,
}

impl<T, F: Fn(&T, &T) -> bool> PriorityQueue<T, F> {
    pub(crate) const fn new(compare: F) -> Self {
        Self {
            storage: VecDeque::new(),
            compare_fn: CompareFn::new(compare),
        }
    }

    pub(crate) fn for_each<Func: Fn(&T)>(&self, func: Func) {
        for (_, value) in self.storage.iter().enumerate().take(self.storage.len()) {
            func(value)
        }
    }

    pub(crate) fn for_each_mut<Func: Fn(&mut T)>(&mut self, func: Func) {
        let len = self.storage.len();
        for (_, value) in self.storage.iter_mut().enumerate().take(len) {
            func(value)
        }
    }

    pub(crate) fn peek(&self, index: usize) -> Option<&T> {
        if index >= self.storage.len() {
            return None;
        }

        Some(&self.storage[index])
    }

    pub(crate) fn peek_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.storage.len() {
            return None;
        }

        Some(&mut self.storage[index])
    }

    pub(crate) fn position(&self, mut func: impl FnMut(&T) -> bool) -> Option<usize> {
        for (i, value) in self.storage.iter().enumerate().take(self.storage.len()) {
            if func(value) {
                return Some(i);
            }
        }
        None
    }

    pub(crate) fn update_at(&mut self, index: usize, update: impl FnOnce(&mut T)) -> bool {
        if index >= self.storage.len() {
            return false;
        }
        update(&mut self.storage[index]);
        self.up_heap(index);
        self.down_heap(index);
        true
    }

    pub(crate) fn update_when(
        &mut self,
        func: impl FnMut(&T) -> bool,
        update: impl FnOnce(&mut T),
    ) -> bool {
        let Some(index) = self.position(func) else {
            return false;
        };
        self.update_at(index, update)
    }

    pub(crate) fn peek_when(&self, func: impl Fn(&T) -> bool) -> Option<&T> {
        for (_, value) in self.storage.iter().enumerate().take(self.storage.len()) {
            if func(value) {
                return Some(value);
            }
        }
        None
    }

    pub(crate) fn peek_when_mut(&mut self, func: impl Fn(&mut T) -> bool) -> Option<&mut T> {
        let len = self.storage.len();
        for (_, value) in self.storage.iter_mut().enumerate().take(len) {
            if func(value) {
                return Some(value);
            }
        }
        None
    }

    pub fn top(&self) -> Option<&T> {
        if self.storage.len() == 0 {
            None
        } else {
            Some(&self.storage[0])
        }
    }

    pub fn top_mut(&mut self) -> Option<&mut T> {
        if self.storage.len() == 0 {
            None
        } else {
            Some(&mut self.storage[0])
        }
    }

    pub fn push(&mut self, val: T) {
        self.storage.push_back(val);
        self.up_heap(self.storage.len() - 1);
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.storage.len() == 0 {
            return None;
        }

        let len = self.storage.len();
        self.storage.swap(0, len - 1);
        let result = self.storage.pop_back();
        if self.storage.len() != 0 {
            self.down_heap(0);
        }
        result
    }

    pub fn pop_when<PFn: Fn(&T) -> bool>(&mut self, condition: PFn) -> Option<T> {
        if self.storage.len() == 0 {
            return None;
        }

        let len = self.storage.len();

        let index = self
            .storage
            .iter_mut()
            .take(len)
            .position(|item| condition(item))?;

        let last_index = self.storage.len() - 1;

        self.storage.swap(index, last_index);
        let result = self.storage.pop_back();
        if index < self.storage.len() {
            self.down_heap(index);
            self.up_heap(index);
        }
        result
    }

    pub const fn len(&self) -> usize {
        self.storage.len()
    }

    pub(crate) fn reheapify(&mut self) {
        if self.storage.len() <= 1 {
            return;
        }
        for i in (0..self.storage.len() / 2).rev() {
            self.down_heap(i);
        }
    }

    fn up_heap(&mut self, idx: usize) {
        let mut the_idx = idx;
        while the_idx > 0 {
            let parent_idx = (the_idx - 1) / 2;

            if !(self.compare_fn.comp_fn)(&self.storage[the_idx], &self.storage[parent_idx]) {
                break;
            }

            self.storage.swap(the_idx, parent_idx);
            the_idx = parent_idx;
        }
    }

    fn down_heap(&mut self, idx: usize) {
        let mut the_idx = idx;
        loop {
            let left_idx = 2 * the_idx + 1;
            if left_idx >= self.storage.len() {
                break;
            }

            let right_idx = 2 * the_idx + 2;
            let mut largest_idx = the_idx;

            if (self.compare_fn.comp_fn)(&self.storage[left_idx], &self.storage[largest_idx]) {
                largest_idx = left_idx;
            }

            if right_idx < self.storage.len()
                && (self.compare_fn.comp_fn)(&self.storage[right_idx], &self.storage[largest_idx])
            {
                largest_idx = right_idx;
            }

            if largest_idx == the_idx {
                break;
            }

            self.storage.swap(the_idx, largest_idx);
            the_idx = largest_idx;
        }
    }
}

fn less_than<T: Ord>(lhs: &T, rhs: &T) -> bool {
    lhs < rhs
}

fn greater_than<T: Ord>(lhs: &T, rhs: &T) -> bool {
    lhs > rhs
}

impl<T: Ord> PriorityQueue<T, fn(&T, &T) -> bool> {
    pub const fn new_gt() -> Self {
        Self::new(greater_than::<T>)
    }

    pub const fn new_lt() -> Self {
        Self::new(less_than::<T>)
    }
}
