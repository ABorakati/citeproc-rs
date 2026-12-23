//! A vector of `Copy` items that stays on the stack while it holds at most `N`.

use core::ops::{Deref, DerefMut};

pub(crate) struct SmallBuf<T, const N: usize> {
    inline: [T; N],
    /// Items in `inline`; unused once `spilled`.
    len: usize,
    heap: Vec<T>,
    spilled: bool,
}

impl<T: Copy + Default, const N: usize> SmallBuf<T, N> {
    #[inline]
    pub fn new() -> Self {
        SmallBuf {
            inline: [T::default(); N],
            len: 0,
            heap: Vec::new(),
            spilled: false,
        }
    }

    /// Moves the items out, leaving `self` empty.
    pub fn take(&mut self) -> Self {
        core::mem::replace(self, Self::new())
    }

    #[inline]
    pub fn push(&mut self, value: T) {
        if !self.spilled {
            if self.len < N {
                self.inline[self.len] = value;
                self.len += 1;
                return;
            }
            self.spill();
        }
        self.heap.push(value);
    }

    #[cold]
    fn spill(&mut self) {
        self.heap.reserve(2 * N + 2);
        self.heap.extend_from_slice(&self.inline[..self.len]);
        self.spilled = true;
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.heap.clear();
        self.spilled = false;
    }

    #[inline]
    fn truncate(&mut self, len: usize) {
        if self.spilled {
            self.heap.truncate(len);
        } else {
            self.len = len;
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        let last = self.last().copied()?;
        self.truncate(self.len() - 1);
        Some(last)
    }

    pub fn insert(&mut self, index: usize, value: T) {
        self.push(value);
        let tail = &mut self[index..];
        let mut i = tail.len() - 1;
        while i > 0 {
            tail[i] = tail[i - 1];
            i -= 1;
        }
        tail[0] = value;
    }

    #[inline]
    pub fn remove(&mut self, index: usize) -> T {
        let items: &mut [T] = self;
        let value = items[index];
        let len = items.len();
        for i in index + 1..len {
            items[i - 1] = items[i];
        }
        self.truncate(len - 1);
        value
    }

    /// Removes the first `count` items.
    pub fn remove_front(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let items: &mut [T] = self;
        let len = items.len();
        for i in count..len {
            items[i - count] = items[i];
        }
        self.truncate(len - count);
    }
}

impl<T: Copy + Default, const N: usize> Deref for SmallBuf<T, N> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        if self.spilled {
            &self.heap
        } else {
            &self.inline[..self.len]
        }
    }
}

impl<T: Copy + Default, const N: usize> DerefMut for SmallBuf<T, N> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        if self.spilled {
            &mut self.heap
        } else {
            &mut self.inline[..self.len]
        }
    }
}
