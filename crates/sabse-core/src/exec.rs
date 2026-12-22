//! Execution seam: bounded command/chunk queue for work that must run on the game's Lua thread (M1).
//!
//! Rules (frozen: `02-game-scripting.md` §10, `04-architecture.md` §4):
//! - other threads may only **enqueue**; the game thread drains (at the top of `lua_pcall` in M1, or from
//!   the fake host in M0);
//! - the queue is **bounded**: overflow is counted and dropped, never unbounded growth or blocking;
//! - every item is stamped with the VM generation it was created for; items whose generation is stale are
//!   dropped with a count (no use-after-free across VM replacement);
//! - the drain respects a per-frame **budget** and leaves the rest for the next frame.
//!
//! M0 scope: pure queue+budget+generation logic, fully tested; no Lua calls here.

use std::collections::VecDeque;

/// Default bound (items) — generous for a frame, small enough to be harmless.
pub const DEFAULT_CAPACITY: usize = 256;

/// A queued unit of work: opaque payload + the VM generation that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItem<T> {
    pub generation: u64,
    pub payload: T,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueueStats {
    pub pushed: u64,
    pub drained: u64,
    pub dropped_full: u64,
    pub dropped_stale: u64,
}

#[derive(Debug)]
pub struct CommandQueue<T> {
    items: VecDeque<WorkItem<T>>,
    capacity: usize,
    stats: QueueStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushError {
    /// Queue is at capacity; the item was dropped (counted in `stats.dropped_full`).
    Full,
}

impl<T> CommandQueue<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: VecDeque::new(),
            capacity: capacity.max(1),
            stats: QueueStats::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn stats(&self) -> QueueStats {
        self.stats
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Enqueue work for the given generation. Returns `Full` when the bound is hit (item dropped, counted).
    pub fn push(&mut self, generation: u64, payload: T) -> Result<(), PushError> {
        if self.items.len() >= self.capacity {
            self.stats.dropped_full = self.stats.dropped_full.saturating_add(1);
            return Err(PushError::Full);
        }
        self.items.push_back(WorkItem {
            generation,
            payload,
        });
        self.stats.pushed = self.stats.pushed.saturating_add(1);
        Ok(())
    }

    /// Drop queued items whose generation no longer matches the live VM (called on publish/teardown).
    pub fn drop_stale(&mut self, live_generation: u64) -> usize {
        let before = self.items.len();
        self.items.retain(|w| w.generation == live_generation);
        let dropped = before - self.items.len();
        self.stats.dropped_stale = self.stats.dropped_stale.saturating_add(dropped as u64);
        dropped
    }

    /// Drain up to `budget` items, handing each to `run` (which returns true if it did work).
    /// Returns the number of items executed. Items for stale generations are dropped while draining.
    pub fn drain<F: FnMut(&mut T) -> bool>(
        &mut self,
        live_generation: u64,
        budget: usize,
        mut run: F,
    ) -> usize {
        let mut executed = 0;
        while executed < budget {
            let Some(front) = self.items.front() else {
                break;
            };
            if front.generation != live_generation {
                self.items.pop_front();
                self.stats.dropped_stale = self.stats.dropped_stale.saturating_add(1);
                continue;
            }
            let Some(mut item) = self.items.pop_front() else {
                break;
            };
            let _did_work = run(&mut item.payload);
            executed += 1;
            self.stats.drained = self.stats.drained.saturating_add(1);
        }
        executed
    }
}

impl<T> Default for CommandQueue<T> {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_drain_fifo() {
        let mut q: CommandQueue<u32> = CommandQueue::with_capacity(8);
        q.push(1, 10).unwrap();
        q.push(1, 20).unwrap();
        let mut seen = Vec::new();
        let n = q.drain(1, 8, |p| {
            seen.push(*p);
            true
        });
        assert_eq!(n, 2);
        assert_eq!(seen, vec![10, 20]);
        assert!(q.is_empty());
        assert_eq!(q.stats().drained, 2);
    }

    #[test]
    fn bounded_drops_full() {
        let mut q: CommandQueue<u32> = CommandQueue::with_capacity(2);
        assert!(q.push(1, 1).is_ok());
        assert!(q.push(1, 2).is_ok());
        assert_eq!(q.push(1, 3).unwrap_err(), PushError::Full);
        assert_eq!(q.len(), 2);
        assert_eq!(q.stats().dropped_full, 1);
    }

    #[test]
    fn budget_leaves_rest_for_next_frame() {
        let mut q: CommandQueue<u32> = CommandQueue::with_capacity(8);
        for i in 0..5 {
            q.push(1, i).unwrap();
        }
        let mut seen = Vec::new();
        let n = q.drain(1, 2, |p| {
            seen.push(*p);
            true
        });
        assert_eq!(n, 2);
        assert_eq!(q.len(), 3);
        let n2 = q.drain(1, 8, |p| {
            seen.push(*p);
            true
        });
        assert_eq!(n2, 3);
        assert_eq!(seen, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn stale_generation_dropped_on_publish() {
        let mut q: CommandQueue<u32> = CommandQueue::with_capacity(8);
        q.push(1, 1).unwrap();
        q.push(1, 2).unwrap();
        q.push(2, 3).unwrap();
        assert_eq!(q.drop_stale(2), 2);
        assert_eq!(q.len(), 1);
        let mut seen = Vec::new();
        let n = q.drain(2, 8, |p| {
            seen.push(*p);
            true
        });
        assert_eq!(n, 1);
        assert_eq!(seen, vec![3]);
        assert_eq!(q.stats().dropped_stale, 2);
    }

    #[test]
    fn drain_drops_stale_encountered_in_flight() {
        let mut q: CommandQueue<u32> = CommandQueue::with_capacity(8);
        q.push(1, 1).unwrap();
        q.push(1, 2).unwrap();
        // drain asked for generation 2: both are stale and get dropped without invoking run
        let mut seen = Vec::new();
        let n = q.drain(2, 8, |p| {
            seen.push(*p);
            true
        });
        assert_eq!(n, 0);
        assert!(seen.is_empty());
        assert_eq!(q.stats().dropped_stale, 2);
    }
}
