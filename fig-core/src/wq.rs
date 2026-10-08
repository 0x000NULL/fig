//! The CPU's write queue (psx-spx "Memory Map", "Write queue"): four words deep, in order. A
//! store goes into the queue and the CPU goes on; the queue writes each entry out over the bus
//! in turn. A read of a location still in the queue waits until it has been written, a full
//! queue makes the next store wait for the oldest entry, and any KSEG1 access waits for the
//! whole queue.
//!
//! Only the timing is modelled: a store's effect is applied when it is issued.

/// The queued stores: when each one has been written out, oldest first.
#[derive(Clone, Copy, Default)]
#[cfg_attr(feature = "savestate", derive(serde::Serialize, serde::Deserialize))]
pub struct WriteQueue {
    /// (word address, cycle it is written by), `len` of them from `head`.
    entries: [(u32, u64); 4],
    head: usize,
    len: usize,
    /// When the last queued store is written (the bus is free of the queue from then).
    free_at: u64,
}

impl WriteQueue {
    /// Every entry is written by `now` (the last one is written by `free_at`): retires them
    /// all at once, as `retire` would, and says so. The common case, on every load.
    #[inline(always)]
    fn drained(&mut self, now: u64) -> bool {
        if now < self.free_at {
            return false;
        }
        self.head = (self.head + self.len) % 4;
        self.len = 0;
        true
    }

    /// Drops the entries already written by `now`.
    #[inline]
    fn retire(&mut self, now: u64) {
        while self.len > 0 && self.entries[self.head].1 <= now {
            self.head = (self.head + 1) % 4;
            self.len -= 1;
        }
    }

    /// The cycle a store issued at `now` can go into the queue (a full queue waits for its
    /// oldest entry), then queues it: `cycles` of bus time after the store before it.
    #[inline]
    pub fn push(&mut self, now: u64, word: u32, cycles: u32) -> u64 {
        self.retire(now);
        let mut at = now;
        if self.len == 4 {
            at = self.entries[self.head].1;
            self.retire(at);
        }
        let done = self.free_at.max(at) + cycles as u64;
        self.entries[(self.head + self.len) % 4] = (word, done);
        self.len += 1;
        self.free_at = done;
        at
    }

    /// The cycle a read of `word` at `now` can go ahead: after the queued store to it, if any
    /// (with every store before it: the queue is in order).
    #[inline]
    pub fn read_at(&mut self, now: u64, word: u32) -> u64 {
        if self.drained(now) {
            return now;
        }
        self.retire(now);
        let mut at = now;
        for i in 0..self.len {
            let (w, done) = self.entries[(self.head + i) % 4];
            if w == word {
                at = done;
            }
        }
        at
    }

    /// The cycle the queue is empty (a KSEG1 access waits for it).
    #[inline]
    pub fn flushed_at(&mut self, now: u64) -> u64 {
        if self.drained(now) {
            return now;
        }
        self.retire(now);
        if self.len == 0 { now } else { self.free_at.max(now) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_waits_for_its_own_store_only() {
        let mut q = WriteQueue::default();
        assert_eq!(q.push(10, 0x100, 8), 10);
        assert_eq!(q.read_at(11, 0x104), 11, "another word reads at once");
        assert_eq!(q.read_at(11, 0x100), 18, "the stored word waits for its write");
        assert_eq!(q.read_at(18, 0x100), 18, "written by then");
    }

    #[test]
    fn stores_drain_in_order_and_a_fifth_waits() {
        let mut q = WriteQueue::default();
        for i in 0..4 {
            assert_eq!(q.push(0, i * 4, 8), 0);
        }
        // Written at 8, 16, 24, 32: the fifth store waits for the first.
        assert_eq!(q.push(1, 0x40, 8), 8);
        assert_eq!(q.flushed_at(9), 40);
        assert_eq!(q.read_at(9, 0x40), 40);
        assert_eq!(q.flushed_at(40), 40);
    }
}
